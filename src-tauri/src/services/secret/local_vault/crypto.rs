use super::{AllowedPurpose, VaultError};
use crate::services::secret::{SecretMaterial, SecretRef, SecretVersion, MAX_SECRET_BYTES};
use argon2::{Algorithm, Argon2, Block, Params, Version};
use chacha20poly1305::{
    aead::{AeadInPlace, KeyInit},
    XChaCha20Poly1305, XNonce,
};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use uuid::Uuid;
use zeroize::Zeroizing;

pub(in crate::services::secret) type Key = Zeroizing<[u8; 32]>;
pub(in crate::services::secret) fn random<const N: usize>() -> Result<[u8; N], VaultError> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| VaultError::Storage)?;
    Ok(bytes)
}

#[derive(Debug, Eq, PartialEq, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct KdfParams {
    algorithm: String,
    memory_kib: u32,
    iterations: u32,
    parallelism: u32,
}

impl Default for KdfParams {
    fn default() -> Self {
        Self {
            algorithm: "argon2id".into(),
            memory_kib: 65_536,
            iterations: 3,
            parallelism: 1,
        }
    }
}

fn derive(passphrase: &str, salt: &[u8; 32]) -> Result<Key, VaultError> {
    // Use fixed costs, never attacker-controlled values from the file.
    let p = KdfParams::default();
    let params = Params::new(p.memory_kib, p.iterations, p.parallelism, Some(32))
        .map_err(|_| VaultError::Storage)?;
    let mut memory = Zeroizing::new(vec![Block::default(); params.block_count()]);
    let mut key = Key::default();
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into_with_memory(
            passphrase.as_bytes(),
            salt,
            key.as_mut(),
            memory.as_mut_slice(),
        )
        .map_err(|_| VaultError::Storage)?;
    Ok(key)
}

pub(super) fn json<T: Serialize>(input: &T) -> Result<Vec<u8>, VaultError> {
    serde_json::to_vec(input).map_err(|_| VaultError::Integrity)
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::services::secret) struct Sealed {
    nonce: [u8; 24],
    ciphertext: Vec<u8>,
}

impl Sealed {
    pub(in crate::services::secret) fn seal(
        key: &Key,
        plain: &[u8],
        aad: &[u8],
    ) -> Result<Self, VaultError> {
        let nonce = random()?;
        let mut buffer = Zeroizing::new(Vec::with_capacity(plain.len() + 16));
        buffer.extend_from_slice(plain);
        XChaCha20Poly1305::new((&**key).into())
            .encrypt_in_place(XNonce::from_slice(&nonce), aad, &mut *buffer)
            .map_err(|_| VaultError::Storage)?;
        Ok(Self {
            nonce,
            ciphertext: std::mem::take(&mut *buffer),
        })
    }
    pub(in crate::services::secret) fn open(
        &self,
        key: &Key,
        aad: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        if !(16..=MAX_SECRET_BYTES + 16).contains(&self.ciphertext.len()) {
            return Err(VaultError::Integrity);
        }
        let mut buffer = Zeroizing::new(self.ciphertext.clone());
        XChaCha20Poly1305::new((&**key).into())
            .decrypt_in_place(XNonce::from_slice(&self.nonce), aad, &mut *buffer)
            .map_err(|_| VaultError::Integrity)?;
        Ok(buffer)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Header {
    schema_version: u8,
    vault_id: String,
    epoch: u64,
    salt: [u8; 32],
    kdf_params: KdfParams,
    wrapped_dek: Sealed,
}

impl Header {
    fn wrap(
        id: String,
        epoch: u64,
        passphrase: &str,
        dek: &Key,
    ) -> Result<(Self, Key), VaultError> {
        let salt = random()?;
        let key = derive(passphrase, &salt)?;
        let params = KdfParams::default();
        let aad = json(&("fyagent/local-vault/dek", 1, &id, epoch, &params, salt))?;
        let wrapped_dek = Sealed::seal(&key, dek.as_slice(), &aad)?;
        Ok((
            Self {
                schema_version: 1,
                vault_id: id,
                epoch,
                salt,
                kdf_params: params,
                wrapped_dek,
            },
            key,
        ))
    }
    fn open(&self, kek: &Key) -> Result<Key, VaultError> {
        let aad = json(&(
            "fyagent/local-vault/dek",
            self.schema_version,
            &self.vault_id,
            self.epoch,
            &self.kdf_params,
            self.salt,
        ))?;
        let plain = self
            .wrapped_dek
            .open(kek, &aad)
            .map_err(|_| VaultError::WrongPassphrase)?;
        if plain.len() != 32 {
            return Err(VaultError::Integrity);
        }
        let mut key = Key::default();
        key.copy_from_slice(&plain);
        Ok(key)
    }
}

// LocalVault is the only backend which may deserialize a VaultBinding.
// A session handle is a separate type and has no persistence representation.
#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Backend {
    LocalVault,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct VaultBinding {
    backend: Backend,
    vault_id: String,
    epoch: u64,
    purpose: AllowedPurpose,
    secret_ref: SecretRef,
    version: SecretVersion,
}

impl VaultBinding {
    pub(crate) fn handle(&self) -> crate::services::secret::SecretHandle {
        crate::services::secret::SecretHandle::new(self.secret_ref.clone(), self.version.clone())
    }
    pub(crate) fn purpose(&self) -> crate::services::secret::SecretPurpose {
        self.purpose.into()
    }
    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    binding: VaultBinding,
    sealed: Sealed,
}

impl Entry {
    fn aad(binding: &VaultBinding) -> Result<Vec<u8>, VaultError> {
        json(&("fyagent/local-vault/entry/v1", binding))
    }
    fn decrypt(&self, key: &Key) -> Result<SecretMaterial, VaultError> {
        let mut plain = self.sealed.open(key, &Self::aad(&self.binding)?)?;
        SecretMaterial::from_native_input(std::mem::take(&mut *plain), self.binding.purpose())
            .map_err(|_| VaultError::Integrity)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Document {
    header: Header,
    pub(super) revision: u64,
    pub(super) operation_id: String,
    entries: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) migration: Option<super::PendingMigration>,
    manifest: Option<Sealed>,
}

impl Document {
    pub(super) fn create(epoch: u64, passphrase: &str) -> Result<(Self, Key, Key), VaultError> {
        let dek = Zeroizing::new(random()?);
        let (header, kek) = Header::wrap(Uuid::new_v4().to_string(), epoch, passphrase, &dek)?;
        Ok((
            Self {
                header,
                revision: 0,
                operation_id: String::new(),
                entries: Vec::new(),
                migration: None,
                manifest: None,
            },
            dek,
            kek,
        ))
    }
    pub(super) fn wrapping_tag(&self) -> Result<[u8; 32], VaultError> {
        use sha2::{Digest, Sha256};
        Ok(Sha256::digest(json(&self.header)?).into())
    }
    pub(super) fn id(&self) -> &str {
        &self.header.vault_id
    }
    pub(super) fn epoch(&self) -> u64 {
        self.header.epoch
    }
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
    pub(super) fn bindings(&self) -> Vec<VaultBinding> {
        self.entries.iter().map(|e| e.binding.clone()).collect()
    }
    pub(super) fn validate_header(&self) -> Result<(), VaultError> {
        if self.header.schema_version != 1
            || self.header.kdf_params != KdfParams::default()
            || self.epoch() == 0
            || self.header.wrapped_dek.ciphertext.len() != 48
            || self.manifest.is_none()
            || Uuid::parse_str(self.id()).map_or(true, |id| id.get_version_num() != 4)
        {
            return Err(VaultError::Integrity);
        }
        Ok(())
    }
    pub(super) fn unlock(&self, passphrase: &str) -> Result<Key, VaultError> {
        self.validate_header()?;
        let key = self.header.open(&derive(passphrase, &self.header.salt)?)?;
        self.verify(&key)?;
        Ok(key)
    }
    pub(super) fn verify_wrapping(&self, kek: &Key, key: &Key) -> Result<(), VaultError> {
        let actual = self.header.open(kek).map_err(|_| VaultError::Integrity)?;
        if !bool::from(actual.as_slice().ct_eq(key.as_slice())) {
            return Err(VaultError::Integrity);
        }
        Ok(())
    }
    pub(super) fn rewrap(&mut self, key: &Key, passphrase: &str) -> Result<Key, VaultError> {
        let (header, kek) = Header::wrap(self.id().to_owned(), self.epoch(), passphrase, key)?;
        self.header = header;
        Ok(kek)
    }
    fn manifest_aad(&self) -> Result<Vec<u8>, VaultError> {
        if let Some(migration) = &self.migration {
            return json(&(
                "fyagent/local-vault/migration/v1",
                &self.header,
                self.revision,
                &self.operation_id,
                &self.entries,
                migration,
            ));
        }

        json(&(
            "fyagent/local-vault/manifest/v1",
            &self.header,
            self.revision,
            &self.operation_id,
            &self.entries,
        ))
    }
    pub(super) fn seal(
        &mut self,
        key: &Key,
        revision: u64,
        operation_id: &str,
    ) -> Result<(), VaultError> {
        self.revision = revision;
        self.operation_id = operation_id.into();
        self.manifest = Some(Sealed::seal(key, &[], &self.manifest_aad()?)?);
        Ok(())
    }
    pub(super) fn verify(&self, key: &Key) -> Result<(), VaultError> {
        self.validate_header()?;
        let tag = self.manifest.as_ref().ok_or(VaultError::Integrity)?;
        if !tag.open(key, &self.manifest_aad()?)?.is_empty() {
            return Err(VaultError::Integrity);
        }
        let mut refs = std::collections::HashSet::new();
        for entry in &self.entries {
            let b = &entry.binding;
            if b.vault_id != self.id() || b.epoch != self.epoch() || !refs.insert(&b.secret_ref) {
                return Err(VaultError::Integrity);
            }
        }
        Ok(())
    }
    pub(super) fn add(
        &mut self,
        key: &Key,
        material: &SecretMaterial,
    ) -> Result<VaultBinding, VaultError> {
        let purpose = AllowedPurpose::try_from(material.purpose())?;
        let binding = VaultBinding {
            backend: Backend::LocalVault,
            vault_id: self.id().to_owned(),
            epoch: self.epoch(),
            purpose,
            secret_ref: SecretRef::generate(),
            version: SecretVersion::generate(),
        };
        let sealed = Sealed::seal(key, material.as_bytes(), &Entry::aad(&binding)?)?;
        self.entries.push(Entry {
            binding: binding.clone(),
            sealed,
        });
        Ok(binding)
    }
    fn position(&self, binding: &VaultBinding) -> Result<usize, VaultError> {
        if binding.vault_id != self.id() || binding.epoch != self.epoch() {
            return Err(VaultError::Stale);
        }
        self.entries
            .iter()
            .position(|entry| entry.binding == *binding)
            .ok_or(VaultError::Missing)
    }
    pub(super) fn get(
        &self,
        key: &Key,
        binding: &VaultBinding,
    ) -> Result<SecretMaterial, VaultError> {
        self.entries[self.position(binding)?].decrypt(key)
    }
    pub(super) fn remove(&mut self, binding: &VaultBinding) -> Result<(), VaultError> {
        let index = self.position(binding)?;
        self.entries.remove(index);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::secret::SecretPurpose;
    #[test]
    fn authenticates_each_entry_ciphertext_nonce_and_full_binding() {
        let key = Zeroizing::new(random().unwrap());
        let b = VaultBinding {
            backend: Backend::LocalVault,
            vault_id: Uuid::new_v4().to_string(),
            epoch: 1,
            purpose: AllowedPurpose::ApiKey,
            secret_ref: SecretRef::generate(),
            version: SecretVersion::generate(),
        };
        let input = SecretMaterial::from_native_input(
            b"synthetic-inert".to_vec(),
            SecretPurpose::CodexApiKey,
        )
        .unwrap();
        let seal = || Sealed::seal(&key, input.as_bytes(), &Entry::aad(&b).unwrap()).unwrap();
        let original = seal();
        assert!(original.nonce != seal().nonce);
        for i in 0..original.ciphertext.len() + 24 + 5 {
            let mut e = Entry {
                binding: b.clone(),
                sealed: original.clone(),
            };
            match i {
                0 => e.binding.epoch += 1,
                1 => e.binding.vault_id = Uuid::new_v4().to_string(),
                2 => e.binding.purpose = AllowedPurpose::CustomHeaderSecret,
                3 => e.binding.secret_ref = SecretRef::generate(),
                4 => e.binding.version = SecretVersion::generate(),
                5..=28 => e.sealed.nonce[i - 5] ^= 1,
                _ => e.sealed.ciphertext[i - 29] ^= 1,
            }
            assert!(matches!(e.decrypt(&key), Err(VaultError::Integrity)));
        }
    }
}
