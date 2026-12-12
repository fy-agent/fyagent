use super::{
    backend::SecretMaterialCallback,
    local_vault::{AllowedPurpose, VaultError},
    SecretAvailability, SecretBackend, SecretHandle, SecretMaterial, SecretPurpose, SecretRef,
};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Mutex};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum NativeState {
    Ready,
    Unavailable,
    Locked,
    Denied,
    Missing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum StorageChoice {
    RetryNative,
    Cancel,
    SessionOnly,
    LocalVault,
}

pub(crate) struct SecretRouter;

impl SecretRouter {
    pub(crate) fn probe(
        backend: &impl SecretBackend,
        existing: Option<&SecretHandle>,
        purpose: SecretPurpose,
    ) -> Result<NativeState, VaultError> {
        AllowedPurpose::try_from(purpose)?;
        let probe = SecretRef::generate();
        let target = existing.map_or(&probe, SecretHandle::secret_ref);
        let result = match backend.probe(target, purpose) {
            Ok(value) => value,
            Err(error) => error.as_probe().ok_or(error)?,
        };
        Ok(match result.availability {
            SecretAvailability::Ready => NativeState::Ready,
            SecretAvailability::Missing if existing.is_none() => NativeState::Ready,
            SecretAvailability::Missing => NativeState::Missing,
            SecretAvailability::Locked => NativeState::Locked,
            SecretAvailability::Denied => NativeState::Denied,
            SecretAvailability::Unavailable => NativeState::Unavailable,
            SecretAvailability::Stale | SecretAvailability::Revoked => {
                return Err(VaultError::Stale)
            }
        })
    }

    pub(crate) fn choose(
        state: NativeState,
        choice: StorageChoice,
        has_existing: bool,
    ) -> Result<StorageChoice, VaultError> {
        if matches!(choice, StorageChoice::Cancel | StorageChoice::RetryNative) {
            return Ok(choice);
        }
        match state {
            NativeState::Unavailable if !has_existing => Ok(choice),
            NativeState::Denied => Err(VaultError::NativeDenied),
            NativeState::Locked => Err(VaultError::NativeLocked),
            NativeState::Missing => Err(VaultError::NativeMissing),
            _ => Err(VaultError::Stale),
        }
    }
}

// No serde, SecretRef, persistent binding, or conversion into one. The handle
// remains in the native caller until the session ends.
#[derive(Clone)]
pub(crate) struct SessionHandle(Uuid);

#[derive(Default)]
pub(crate) struct SessionMemoryBackend {
    entries: Mutex<HashMap<Uuid, SecretMaterial>>,
}

impl SessionMemoryBackend {
    pub(crate) fn save(
        &self,
        material: SecretMaterial,
        requires_disk: bool,
    ) -> Result<SessionHandle, VaultError> {
        AllowedPurpose::try_from(material.purpose())?;
        if requires_disk {
            return Err(VaultError::SessionDiskForbidden);
        }
        let mut entries = self.entries.lock().map_err(|_| VaultError::Storage)?;
        let handle = SessionHandle(Uuid::new_v4());
        entries.insert(handle.0, material);
        Ok(handle)
    }

    pub(crate) fn with_material<C: SecretMaterialCallback>(
        &self,
        handle: &SessionHandle,
        purpose: SecretPurpose,
        callback: C,
    ) -> Result<C::Output, VaultError> {
        AllowedPurpose::try_from(purpose)?;
        let entries = self.entries.lock().map_err(|_| VaultError::Storage)?;
        let material = entries.get(&handle.0).ok_or(VaultError::Missing)?;
        if material.purpose() != purpose {
            return Err(VaultError::ForbiddenPurpose);
        }
        Ok(callback.consume(material.as_bytes()))
    }

    pub(crate) fn clear(&self) {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::secret::{
        MaterialMatches, MemoryFailureMode, MemorySecretBackend, SecretService,
        UnavailableSecretBackend,
    };

    #[test]
    fn explicit_route_preserves_existing_and_separates_probe_failures() {
        let purpose = SecretPurpose::CodexApiKey;
        let backend = MemorySecretBackend::new();
        let existing = SecretService::new(backend.clone()).reserve();
        assert_eq!(
            SecretRouter::probe(&backend, None, purpose),
            Ok(NativeState::Ready)
        );
        assert_eq!(
            SecretRouter::probe(&backend, Some(&existing), purpose),
            Ok(NativeState::Missing)
        );
        for (mode, state) in [
            (MemoryFailureMode::Locked, NativeState::Locked),
            (MemoryFailureMode::Denied, NativeState::Denied),
            (MemoryFailureMode::Unavailable, NativeState::Unavailable),
        ] {
            backend.set_mode(mode);
            assert_eq!(SecretRouter::probe(&backend, None, purpose), Ok(state));
            assert!(SecretRouter::choose(state, StorageChoice::LocalVault, true).is_err());
            assert_eq!(
                SecretRouter::choose(state, StorageChoice::LocalVault, false).is_ok(),
                state == NativeState::Unavailable
            );
        }
        let state = SecretRouter::probe(&UnavailableSecretBackend::new(), None, purpose).unwrap();
        let before = backend.operation_count();
        for choice in [
            StorageChoice::Cancel,
            StorageChoice::RetryNative,
            StorageChoice::LocalVault,
            StorageChoice::SessionOnly,
        ] {
            assert_eq!(SecretRouter::choose(state, choice, false), Ok(choice));
        }
        assert_eq!(backend.operation_count(), before);
    }

    #[test]
    fn session_rejects_non_whitelisted_purposes_and_disk_then_forgets() {
        let store = SessionMemoryBackend::default();
        let make = |purpose| {
            SecretMaterial::from_native_input(b"synthetic-inert".to_vec(), purpose).unwrap()
        };
        for purpose in [
            SecretPurpose::ManagedOAuthCredential,
            SecretPurpose::SnapshotEncryptionKey,
            SecretPurpose::NativeWrappingKey,
        ] {
            assert!(matches!(
                store.save(make(purpose), false),
                Err(VaultError::ForbiddenPurpose)
            ));
        }
        let api = SecretPurpose::CodexApiKey;
        let header = SecretPurpose::CustomHeaderSecret;
        assert!(matches!(
            store.save(make(api), true),
            Err(VaultError::SessionDiskForbidden)
        ));
        assert!(store.entries.lock().unwrap().is_empty());
        for purpose in [api, header] {
            let handle = store.save(make(purpose), false).unwrap();
            let matches = || MaterialMatches::new(b"synthetic-inert");
            assert_eq!(store.with_material(&handle, purpose, matches()), Ok(true));
            assert_eq!(
                store.with_material(&handle, SecretPurpose::ManagedOAuthCredential, matches()),
                Err(VaultError::ForbiddenPurpose)
            );
            assert_eq!(
                SessionMemoryBackend::default().with_material(&handle, purpose, matches()),
                Err(VaultError::Missing)
            );
            store.clear();
            assert_eq!(
                store.with_material(&handle, purpose, matches()),
                Err(VaultError::Missing)
            );
        }
    }
}
