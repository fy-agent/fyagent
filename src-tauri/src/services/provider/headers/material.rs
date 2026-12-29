use super::*;
use crate::database::dao::provider_headers::{Admission, Ledger, Set};
use crate::services::secret::{
    local_vault::{LocalEncryptedVaultBackend, VaultBinding, VaultError},
    DecodeSecret, SecretAvailability, SecretBackend, SecretErrorCode, SecretHandle, SecretMaterial,
    SecretPurpose, SecretService, SecretServiceError,
};
#[cfg(any(test, target_os = "macos"))]
use crate::services::secret::{wrap::WrappedBinding, SharedWrapStore};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

const PURPOSE: SecretPurpose = SecretPurpose::CustomHeaderSecret;
pub(super) type Native = SecretService<Box<dyn SecretBackend>>;

pub(super) struct Credentials<'a> {
    pub native: &'a Native,
    pub vault: Option<&'a LocalEncryptedVaultBackend>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "backend", rename_all = "camelCase", deny_unknown_fields)]
enum Binding {
    Native {
        handle: SecretHandle,
    },
    LocalVault {
        binding: VaultBinding,
    },
    #[cfg(any(test, target_os = "macos"))]
    Wrapped {
        binding: WrappedBinding,
    },
}

impl From<SecretServiceError> for HeaderError {
    fn from(error: SecretServiceError) -> Self {
        match error.code() {
            SecretErrorCode::Missing => HeaderCode::CredentialMissing,
            SecretErrorCode::Locked => HeaderCode::CredentialLocked,
            SecretErrorCode::PermissionDenied => HeaderCode::CredentialDenied,
            _ => HeaderCode::CredentialUnavailable,
        }
        .into()
    }
}
impl From<VaultError> for HeaderError {
    fn from(error: VaultError) -> Self {
        match error {
            VaultError::Missing | VaultError::Stale => HeaderCode::CredentialMissing,
            VaultError::Locked | VaultError::Cooldown => HeaderCode::CredentialLocked,
            _ => HeaderCode::CredentialUnavailable,
        }
        .into()
    }
}

fn tag(owner: &str, provider: &str, id: &str, name: &str, origin: &str, reference: &str) -> String {
    let mut digest = Sha256::new();
    for part in [owner, provider, id, name, origin, reference] {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part.as_bytes());
    }
    format!("fyh1:{:x}:", digest.finalize())
}

impl Credentials<'_> {
    fn vault(&self) -> Result<&LocalEncryptedVaultBackend, HeaderError> {
        self.vault.ok_or(HeaderCode::CredentialUnavailable.into())
    }
    #[cfg(any(test, target_os = "macos"))]
    fn wrapped(&self) -> Result<&SharedWrapStore, HeaderError> {
        self.vault()?
            .wrapped
            .as_ref()
            .ok_or(HeaderCode::CredentialUnavailable.into())
    }
    fn read(&self, binding: &Binding, tag: &str) -> Result<Zeroizing<String>, HeaderError> {
        let callback = DecodeSecret::new(|bytes: &[u8]| {
            let raw = bytes
                .strip_prefix(tag.as_bytes())
                .ok_or(HeaderCode::CredentialMissing)?;
            let value = std::str::from_utf8(raw).map_err(|_| HeaderCode::CredentialMissing)?;
            validate_value(value)?;
            Ok::<_, HeaderError>(Zeroizing::new(value.to_owned()))
        });
        match binding {
            Binding::Native { handle } => self.native.with_material(handle, PURPOSE, callback)?,
            Binding::LocalVault { binding } => {
                self.vault()?.with_material(binding, PURPOSE, callback)?
            }
            #[cfg(any(test, target_os = "macos"))]
            Binding::Wrapped { binding } => {
                self.wrapped()?.with_material(binding, PURPOSE, callback)?
            }
        }
    }
    pub fn resolve(
        &self,
        ledger: &Ledger,
        provider: &str,
        set: &Set,
        id: &str,
        name: &str,
        reference: &str,
    ) -> Result<Zeroizing<String>, HeaderError> {
        if !set.rows.iter().any(|r| {
            r.id == id
                && r.name.eq_ignore_ascii_case(name)
                && r.source == "credential"
                && r.argument == reference
        }) {
            return Err(HeaderCode::CredentialMissing.into());
        }
        let raw = ledger
            .binding(provider, set, id, name, reference)?
            .ok_or(HeaderCode::CredentialMissing)?;
        let binding: Binding =
            serde_json::from_str(&raw).map_err(|_| HeaderCode::CredentialMissing)?;
        self.read(
            &binding,
            &tag(&set.owner, provider, id, name, &set.origin, reference),
        )
    }
    pub(super) fn resolve_staged(
        &self,
        ledger: &Ledger,
        a: &Admission<'_>,
        id: &str,
        name: &str,
        reference: &str,
    ) -> Result<Zeroizing<String>, HeaderError> {
        let raw = ledger
            .staged_binding(a, id, name, reference)?
            .ok_or(HeaderCode::CredentialMissing)?;
        let binding: Binding =
            serde_json::from_str(&raw).map_err(|_| HeaderCode::CredentialMissing)?;
        self.read(
            &binding,
            &tag(a.owner, a.provider, id, name, a.origin, reference),
        )
    }
    pub fn create(
        &self,
        ledger: &Ledger,
        a: &Admission<'_>,
        row: &ResolvedRow,
        kind: HeaderStoreKind,
    ) -> Result<String, HeaderError> {
        let reference = format!("hc_{}", uuid::Uuid::new_v4().simple());
        let name = row.name.as_str();
        let tag = tag(a.owner, a.provider, &row.id, name, a.origin, &reference);
        let mut bytes = Vec::with_capacity(tag.len() + row.value.len());
        bytes.extend_from_slice(tag.as_bytes());
        bytes.extend_from_slice(row.value.as_bytes());
        let material = SecretMaterial::from_native_input(bytes, PURPOSE)
            .map_err(|_| HeaderCode::InvalidValue)?;
        let reserve = |binding: &Binding| -> Result<(), HeaderError> {
            let encoded = serde_json::to_string(binding).map_err(|_| HeaderCode::Storage)?;
            ledger.reserve(a, &row.id, name, &reference, &encoded)?;
            Ok(())
        };
        let binding = match kind {
            HeaderStoreKind::Native => {
                let handle = self.native.reserve();
                reserve(&Binding::Native {
                    handle: handle.clone(),
                })?;
                self.native.create_reserved(&handle, material, PURPOSE)?;
                Binding::Native { handle }
            }
            HeaderStoreKind::LocalVault => {
                let vault = self.vault()?;
                let revision = vault.status()?.revision;
                let binding = vault.create_with_admission(
                    &uuid::Uuid::new_v4().to_string(),
                    revision,
                    material,
                    |binding| {
                        reserve(&Binding::LocalVault {
                            binding: binding.clone(),
                        })
                        .map_err(|_| VaultError::Storage)
                    },
                )?;
                Binding::LocalVault { binding }
            }
        };
        if !bool::from(
            self.read(&binding, &tag)?
                .as_bytes()
                .ct_eq(row.value.as_bytes()),
        ) {
            return Err(HeaderCode::CredentialUnavailable.into());
        }
        Ok(reference)
    }
    fn absent(&self, binding: &Binding) -> Result<bool, HeaderError> {
        match binding {
            Binding::Native { handle } => {
                Ok(self.native.probe(handle, PURPOSE)?.availability()
                    == SecretAvailability::Missing)
            }
            #[cfg(any(test, target_os = "macos"))]
            Binding::Wrapped { binding } => match self.wrapped()?.with_material(
                binding,
                PURPOSE,
                DecodeSecret::new(|_: &[u8]| ()),
            ) {
                Err(VaultError::Missing) => Ok(true),
                Ok(()) => Ok(false),
                Err(err) => Err(err.into()),
            },
            Binding::LocalVault { binding } => match self.vault()?.with_material(
                binding,
                PURPOSE,
                DecodeSecret::new(|_: &[u8]| ()),
            ) {
                Err(VaultError::Missing | VaultError::Stale) => Ok(true),
                Ok(()) => Ok(false),
                Err(err) => Err(err.into()),
            },
        }
    }
    pub fn cleanup(&self, ledger: &Ledger, owner: &str) -> Result<(), HeaderError> {
        let mut result = Ok(());
        for orphan in ledger.orphans(owner)? {
            let cleanup = (|| {
                let binding: Binding =
                    serde_json::from_str(&orphan.binding).map_err(|_| HeaderCode::Storage)?;
                let tag = tag(
                    owner,
                    &orphan.provider,
                    &orphan.id,
                    &orphan.name,
                    &orphan.origin,
                    &orphan.reference,
                );
                // An uncertain or externally replaced item must not be deleted.
                // Keep the durable orphan row so an explicit retry can settle it.
                if self.absent(&binding)? {
                    // Interrupted between admission and creation, or between a
                    // verified deletion and its SQLite acknowledgement.
                    ledger.cleared(&orphan.reference)?;
                    return Ok(());
                }
                self.read(&binding, &tag)?;
                match &binding {
                    Binding::Native { handle } => {
                        self.native.delete(handle)?;
                    }
                    #[cfg(any(test, target_os = "macos"))]
                    Binding::Wrapped { binding } => {
                        let wrapped = self.wrapped()?;
                        wrapped.remove(
                            &uuid::Uuid::new_v4().to_string(),
                            wrapped.revision()?,
                            binding,
                        )?;
                    }
                    Binding::LocalVault { binding } => {
                        let vault = self.vault()?;
                        vault.remove(
                            &uuid::Uuid::new_v4().to_string(),
                            vault.status()?.revision,
                            binding,
                        )?;
                    }
                }
                if !self.absent(&binding)? {
                    return Err(HeaderCode::Unknown.into());
                }
                ledger.cleared(&orphan.reference)?;
                Ok::<(), HeaderError>(())
            })();
            if cleanup.is_err() && result.is_ok() {
                result = cleanup;
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{database::dao::provider_headers::Row, services::secret::MemorySecretBackend};
    fn sample() -> ResolvedRow {
        ResolvedRow {
            id: "stable-a".into(),
            original_name: "X-Gateway-Auth".into(),
            name: HeaderName::from_static("x-gateway-auth"),
            value: Zeroizing::new("synthetic-header-fixture".to_owned()),
            sensitive: true,
            variable: None,
        }
    }
    #[test]
    fn admission_binding_and_compensation_are_idempotent_and_device_only() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap().join("headers.sqlite3");
        std::fs::File::create(&path).unwrap();
        let mut ledger = Ledger::open(&path, true).unwrap();
        let memory = MemorySecretBackend::new();
        let service: Native = SecretService::new(Box::new(memory.clone()));
        let credentials = Credentials {
            native: &service,
            vault: None,
        };
        let a = Admission {
            operation: "op1",
            stamp: "first",
            preview: "preview1",
            provider: "provider-a",
            owner: "route-a",
            origin: "https://gateway.invalid",
            expected: 0,
        };
        ledger.admit(&a).unwrap();
        assert!(ledger.admit(&a).is_err());
        let row = sample();
        let reference = credentials
            .create(&ledger, &a, &row, HeaderStoreKind::Native)
            .unwrap();
        ledger
            .publishing(
                &a,
                &[Row {
                    id: row.id.clone(),
                    name: row.original_name.clone(),
                    source: "credential".into(),
                    argument: reference.clone(),
                    sensitive: true,
                }],
            )
            .unwrap();
        ledger.verified(&a, "proof").unwrap();
        ledger.finish(&a, "definition", "proof").unwrap();
        let set = ledger.get(a.provider).unwrap().unwrap();
        let read = |provider: &str, id: &str, name: &str| {
            credentials.resolve(&ledger, provider, &set, id, name, &reference)
        };
        assert!(
            read(a.provider, &row.id, row.name.as_str())
                .unwrap()
                .as_str()
                == row.value.as_str()
        );
        for (provider, id, name) in [
            ("wrong-provider", row.id.as_str(), row.name.as_str()),
            (a.provider, "wrong-id", row.name.as_str()),
            (a.provider, row.id.as_str(), "wrong-name"),
        ] {
            assert!(read(provider, id, name).is_err());
        }
        let op = Admission {
            operation: "op2",
            preview: "preview2",
            expected: 1,
            ..a
        };
        ledger.admit(&op).unwrap();
        credentials
            .create(&ledger, &op, &row, HeaderStoreKind::Native)
            .unwrap();
        ledger.abort(op.operation, false).unwrap();
        let pending = ledger.orphans(a.owner).unwrap();
        let Binding::Native { handle } = serde_json::from_str(&pending[0].binding).unwrap() else {
            panic!("expected native");
        };
        assert!(memory.contains(handle.secret_ref()));
        credentials.cleanup(&ledger, a.owner).unwrap();
        credentials.cleanup(&ledger, a.owner).unwrap();
        assert!(!memory.contains(handle.secret_ref()));
        assert!(credentials
            .resolve(
                &ledger,
                a.provider,
                &set,
                &row.id,
                row.name.as_str(),
                &reference
            )
            .is_ok());
        assert!(ledger.orphans(a.owner).unwrap().is_empty());
        let persisted = std::fs::read(path).unwrap();
        assert!(!persisted
            .windows(row.value.len())
            .any(|w| w == row.value.as_bytes()));
    }
    #[test]
    fn missing_reservation_does_not_block_the_next_owned_orphan() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap().join("headers.sqlite3");
        std::fs::File::create(&path).unwrap();
        let mut ledger = Ledger::open(&path, true).unwrap();
        let memory = MemorySecretBackend::new();
        let native: Native = SecretService::new(Box::new(memory.clone()));
        let credentials = Credentials {
            native: &native,
            vault: None,
        };
        let a = Admission {
            operation: "op1",
            preview: "preview1",
            provider: "provider-a",
            owner: "issuer",
            origin: "https://gateway.invalid",
            expected: 0,
            stamp: "public",
        };
        ledger.admit(&a).unwrap();
        let missing = Binding::Native {
            handle: native.reserve(),
        };
        ledger
            .reserve(
                &a,
                "interrupted",
                "x-first",
                "hc_missing",
                &serde_json::to_string(&missing).unwrap(),
            )
            .unwrap();
        let reference = credentials
            .create(&ledger, &a, &sample(), HeaderStoreKind::Native)
            .unwrap();
        ledger.abort(a.operation, false).unwrap();
        let orphans = ledger.orphans(a.owner).unwrap();
        let orphan = orphans.iter().find(|o| o.reference == reference).unwrap();
        let Binding::Native { handle } = serde_json::from_str(&orphan.binding).unwrap() else {
            panic!("expected a native fixture");
        };
        assert!(memory.contains(handle.secret_ref()));
        credentials.cleanup(&ledger, a.owner).unwrap();
        assert!(ledger.orphans(a.owner).unwrap().is_empty());
        assert!(!memory.contains(handle.secret_ref()));
    }

    #[cfg(any(test, target_os = "macos"))]
    #[test]
    fn wrapped_binding_roundtrip_absent_cleanup_and_missing_key_fail_closed() {
        use crate::services::secret::wrap::WrapKeyStore;
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().canonicalize().unwrap().join("headers.sqlite3");
        std::fs::File::create(&db_path).unwrap();
        let mut ledger = Ledger::open(&db_path, true).unwrap();
        let memory = MemorySecretBackend::new();
        let service: Native = SecretService::new(Box::new(memory.clone()));
        let mut local = LocalEncryptedVaultBackend::new(temp.path().join("local"));
        let wrapped = std::sync::Arc::new(WrapKeyStore::new(
            temp.path().join("wrap"),
            Box::new(memory.clone()) as Box<dyn SecretBackend>,
        ));
        local.wrapped = Some(wrapped.clone());
        let credentials = Credentials {
            native: &service,
            vault: Some(&local),
        };
        let a = Admission {
            operation: "op-wrap-1",
            stamp: "s1",
            preview: "p1",
            provider: "provider-w",
            owner: "owner-w",
            origin: "https://gateway.invalid",
            expected: 0,
        };
        ledger.admit(&a).unwrap();
        let row = sample();
        let reference = "hc_wrapped_test";
        let header_tag = tag(
            a.owner,
            a.provider,
            &row.id,
            row.name.as_str(),
            a.origin,
            reference,
        );
        let mut bytes = Vec::with_capacity(header_tag.len() + row.value.len());
        bytes.extend_from_slice(header_tag.as_bytes());
        bytes.extend_from_slice(row.value.as_bytes());
        let secret = SecretMaterial::from_native_input(bytes, PURPOSE).unwrap();
        let wrapped_binding = wrapped
            .create_new(&uuid::Uuid::new_v4().to_string(), 0, secret)
            .unwrap();
        let binding = Binding::Wrapped {
            binding: wrapped_binding.clone(),
        };
        ledger
            .reserve(
                &a,
                &row.id,
                row.name.as_str(),
                reference,
                &serde_json::to_string(&binding).unwrap(),
            )
            .unwrap();
        ledger
            .publishing(
                &a,
                &[Row {
                    id: row.id.clone(),
                    name: row.original_name.clone(),
                    source: "credential".into(),
                    argument: reference.into(),
                    sensitive: true,
                }],
            )
            .unwrap();
        ledger.verified(&a, "proof").unwrap();
        ledger.finish(&a, "definition", "proof").unwrap();
        let set = ledger.get(a.provider).unwrap().unwrap();
        assert_eq!(
            credentials
                .resolve(
                    &ledger,
                    a.provider,
                    &set,
                    &row.id,
                    row.name.as_str(),
                    reference
                )
                .unwrap()
                .as_str(),
            row.value.as_str()
        );
        assert!(!credentials.absent(&binding).unwrap());

        // Missing wrap key must fail closed as CredentialUnavailable (not Missing).
        assert_eq!(
            HeaderError::from(VaultError::WrapKeyMissing).code,
            HeaderCode::CredentialUnavailable
        );

        // Cleanup of an orphaned wrapped binding removes it and clears the ledger row.
        let op2 = Admission {
            operation: "op-wrap-2",
            preview: "p2",
            expected: 1,
            ..a
        };
        ledger.admit(&op2).unwrap();
        let orphan_ref = "hc_wrapped_orphan";
        let orphan_tag = tag(
            op2.owner,
            op2.provider,
            &row.id,
            row.name.as_str(),
            op2.origin,
            orphan_ref,
        );
        let mut orphan_bytes = Vec::with_capacity(orphan_tag.len() + row.value.len());
        orphan_bytes.extend_from_slice(orphan_tag.as_bytes());
        orphan_bytes.extend_from_slice(row.value.as_bytes());
        let orphan_secret = SecretMaterial::from_native_input(orphan_bytes, PURPOSE).unwrap();
        let orphan_binding = Binding::Wrapped {
            binding: wrapped
                .create_new(&uuid::Uuid::new_v4().to_string(), 1, orphan_secret)
                .unwrap(),
        };
        ledger
            .reserve(
                &op2,
                &row.id,
                row.name.as_str(),
                orphan_ref,
                &serde_json::to_string(&orphan_binding).unwrap(),
            )
            .unwrap();
        ledger.abort(op2.operation, false).unwrap();
        credentials.cleanup(&ledger, a.owner).unwrap();
        assert!(ledger.orphans(a.owner).unwrap().is_empty());
        assert!(credentials.absent(&orphan_binding).unwrap());
        // Original published wrapped binding remains readable.
        assert_eq!(
            credentials
                .resolve(
                    &ledger,
                    a.provider,
                    &set,
                    &row.id,
                    row.name.as_str(),
                    reference
                )
                .unwrap()
                .as_str(),
            row.value.as_str()
        );
    }
}
