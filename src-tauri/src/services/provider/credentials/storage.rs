//! Durable ownership is a native DB record. Choosing another backend never
//! turns an old reference into a credential in the newly selected store.
use super::*;
use crate::database::CredentialStorage;
use crate::provider::ProviderStorageIntent as Intent;
use crate::services::secret::{
    local_vault::{MigrationPosition, MigrationTarget, VaultBinding, VaultError},
    session::{SecretRouter, StorageChoice},
    SecretHandle, SecretMaterialCallback,
};
fn vault_error(e: VaultError) -> AppError {
    let code = match e {
        VaultError::Locked | VaultError::NativeLocked => "provider_secret_locked",
        VaultError::NativeDenied => "provider_secret_denied",
        VaultError::Missing | VaultError::NativeMissing => "provider_secret_missing",
        VaultError::NativeUnavailable => "provider_secret_unavailable",
        VaultError::Stale => "provider_secret_stale",
        VaultError::ConfirmationRequired => "provider_secret_confirmation_required",
        #[cfg(any(test, target_os = "macos"))]
        VaultError::WrapKeyMissing => "provider_wrap_key_missing",
        _ => "provider_secret_operation_failed",
    };
    AppError::Message(code.into())
}

pub(super) fn with_material<C: SecretMaterialCallback>(
    db: &Database,
    record: &ProviderCredentialRecord,
    decode: C,
) -> Result<C::Output, AppError> {
    match &record.storage {
        None => db
            .provider_secrets
            .with_material(&record.handle, PURPOSE, decode)
            .map_err(secret_error),
        Some(CredentialStorage::Local(binding)) => db
            .credential_stores
            .local
            .with_material(binding, PURPOSE, decode)
            .map_err(vault_error),
        #[cfg(any(test, target_os = "macos"))]
        Some(CredentialStorage::Wrapped(binding)) => db
            .credential_stores
            .wrapped
            .with_material(binding, PURPOSE, decode)
            .map_err(vault_error),
    }
}

pub(super) fn remove(db: &Database, record: &ProviderCredentialRecord) -> Result<(), AppError> {
    let op = uuid::Uuid::new_v4().to_string();
    let stores = &db.credential_stores;
    let result = match &record.storage {
        None => db
            .provider_secrets
            .delete(&record.handle)
            .map(|_| ())
            .map_err(VaultError::from),
        Some(CredentialStorage::Local(binding)) => stores
            .local
            .status()
            .and_then(|s| stores.local.remove(&op, s.revision, binding)),
        #[cfg(any(test, target_os = "macos"))]
        Some(CredentialStorage::Wrapped(binding)) => stores
            .wrapped
            .revision()
            .and_then(|v| stores.wrapped.remove(&op, v, binding)),
    };
    match result {
        Ok(()) | Err(VaultError::NativeMissing | VaultError::Missing) => Ok(()),
        Err(e) => Err(vault_error(e)),
    }
}

fn matches_store(intent: Option<Intent>, storage: Option<&CredentialStorage>) -> bool {
    match intent {
        None => storage.is_none(),
        Some(Intent::LocalVault { .. }) => matches!(storage, Some(CredentialStorage::Local(_))),
        #[cfg(any(test, target_os = "macos"))]
        Some(Intent::Wrapped { .. }) => matches!(storage, Some(CredentialStorage::Wrapped(_))),
    }
}

pub(super) fn selected(
    db: &Database,
    provider: &Provider,
    existing: Option<&Provider>,
    material: &CredentialMaterial,
    target: SaveTarget,
) -> Result<Option<Intent>, AppError> {
    let choice = provider.meta.as_ref().and_then(|m| m.native_storage);
    if target == SaveTarget::InactiveCopy
        && !matches!(
            choice,
            Some(Intent::LocalVault {
                plaintext_confirmed: false,
                ..
            })
        )
    {
        return Err(invalid());
    }
    let previous = existing
        .filter(|p| binding(p).is_some())
        .map(|p| ProviderCredentials::record(db, p))
        .transpose()?;
    let Some(intent) = choice else {
        // Reusing an existing key is handled by the caller. Any rotation of
        // a non-native binding requires fresh confirmation and a revision.
        if previous.as_ref().is_some_and(|r| r.storage.is_some()) {
            return Err(vault_error(VaultError::ConfirmationRequired));
        }
        return Ok(None);
    };
    if !material.api_key_only() {
        return Err(invalid());
    }
    if let Some(record) = &previous {
        if !matches_store(choice, record.storage.as_ref()) {
            return Err(invalid());
        }
    }
    match intent {
        Intent::LocalVault {
            revision,
            plaintext_confirmed,
        } => {
            if !plaintext_confirmed && target != SaveTarget::InactiveCopy {
                return Err(vault_error(VaultError::ConfirmationRequired));
            }
            if previous.is_none() {
                let state =
                    SecretRouter::probe(db.provider_secrets.native_backend(), None, PURPOSE)
                        .map_err(vault_error)?;
                SecretRouter::choose(state, StorageChoice::LocalVault, false)
                    .map_err(vault_error)?;
            }
            let status = db.credential_stores.local.status().map_err(vault_error)?;
            if status.revision != revision {
                return Err(vault_error(VaultError::Stale));
            }
            if status.state != crate::services::secret::local_vault::VaultState::Unlocked {
                return Err(vault_error(VaultError::Locked));
            }
        }
        #[cfg(any(test, target_os = "macos"))]
        Intent::Wrapped {
            revision,
            plaintext_confirmed,
        } => {
            if !plaintext_confirmed
                || db
                    .credential_stores
                    .wrapped
                    .revision()
                    .map_err(vault_error)?
                    != revision
            {
                return Err(invalid());
            }
            if previous.is_none()
                && SecretRouter::probe(db.provider_secrets.native_backend(), None, PURPOSE)
                    .map_err(vault_error)?
                    != crate::services::secret::session::NativeState::Ready
            {
                return Err(invalid());
            }
        }
    }
    Ok(choice)
}

pub(super) fn create(
    db: &Database,
    provider: &Provider,
    material: &CredentialMaterial,
    choice: Option<Intent>,
) -> Result<ProviderCredentialRecord, AppError> {
    let encoded = material.encode()?;
    let payload =
        SecretMaterial::from_native_input(encoded.to_vec(), PURPOSE).map_err(secret_error)?;
    let op = uuid::Uuid::new_v4();
    let mut record = ProviderCredentialRecord {
        id: format!("pc_{}", op.simple()),
        provider_id: provider.id.clone(),
        handle: db.provider_secrets.reserve(),
        status: "pending".into(),
        storage: None,
    };
    let mut admit = |storage: CredentialStorage| {
        record.handle = storage.validated_handle().ok_or(VaultError::InvalidInput)?;
        record.storage = Some(storage);
        db.admit_provider_credential(&record)
            .map_err(|_| VaultError::Storage)
    };
    match choice {
        None => {
            db.admit_provider_credential(&record)?;
            db.provider_secrets
                .create_reserved(&record.handle, payload, PURPOSE)
                .map_err(secret_error)?;
        }
        Some(Intent::LocalVault { revision, .. }) => {
            db.credential_stores
                .local
                .create_with_admission(&op.to_string(), revision, payload, |b| {
                    admit(CredentialStorage::Local(b.clone()))
                })
                .map_err(vault_error)?;
        }
        #[cfg(any(test, target_os = "macos"))]
        Some(Intent::Wrapped { revision, .. }) => {
            db.credential_stores
                .wrapped
                .create_with_admission(&op.to_string(), revision, payload, |b| {
                    admit(CredentialStorage::Wrapped(b.clone()))
                })
                .map_err(vault_error)?;
        }
    }
    Ok(record)
}

pub(super) fn can_resume(record: &ProviderCredentialRecord, choice: Option<Intent>) -> bool {
    matches_store(choice, record.storage.as_ref())
}

struct Migration<'a> {
    db: &'a Database,
    provider_id: &'a str,
}
impl Migration<'_> {
    fn current_record(&self) -> Result<ProviderCredentialRecord, VaultError> {
        let provider = self
            .db
            .get_provider_by_id(self.provider_id, "codex")
            .map_err(|_| VaultError::Storage)?
            .ok_or(VaultError::Stale)?;
        ProviderCredentials::record(self.db, &provider).map_err(|_| VaultError::Stale)
    }
}
impl MigrationTarget for Migration<'_> {
    fn current(
        &self,
        source: &VaultBinding,
        target: &SecretHandle,
    ) -> Result<MigrationPosition, VaultError> {
        let r = self.current_record()?;
        Ok(match &r.storage {
            Some(CredentialStorage::Local(b)) if b == source => MigrationPosition::Local,
            None if r.handle == *target => MigrationPosition::Native,
            _ => MigrationPosition::Conflict,
        })
    }
    fn switch(&self, source: &VaultBinding, target: &SecretHandle) -> Result<(), VaultError> {
        let r = self.current_record()?;
        if r.storage.as_ref() != Some(&CredentialStorage::Local(source.clone()))
            || !self
                .db
                .switch_provider_to_native(&r, target)
                .map_err(|_| VaultError::Storage)?
        {
            return Err(VaultError::Stale);
        }
        Ok(())
    }
}
impl ProviderCredentials {
    pub(crate) fn migrate_to_native(
        db: &Database,
        provider_id: &str,
        op: &str,
        revision: u64,
    ) -> Result<(), VaultError> {
        let _guard = db
            .provider_secret_guard
            .lock()
            .map_err(|_| VaultError::Busy)?;
        let target = Migration { db, provider_id };
        let vault = &db.credential_stores.local;
        let binding = match vault.pending_migration()? {
            Some(pending)
                if pending.operation_id == op && pending.expected_revision == revision =>
            {
                pending.binding
            }
            Some(_) => return Err(VaultError::MigrationPending),
            None => match target.current_record()?.storage {
                Some(CredentialStorage::Local(b)) => b,
                _ => return Err(VaultError::Stale),
            },
        };
        vault.migrate_to_native(
            op,
            revision,
            &binding,
            db.provider_secrets.native_backend(),
            &target,
        )?;
        Ok(())
    }
}
