//! Explicit macOS enrollment for new API keys and custom header secrets.
//! Native entries are never imported or rewritten implicitly. There is one
//! opaque native identity per store, admitted durably before SecItemAdd.
use super::{
    backend::SecretMaterialCallback,
    local_vault::{
        crypto::{random, Key, Sealed},
        storage::PrivateFiles,
        validate_operation, AllowedPurpose, VaultError,
    },
    SecretBackend, SecretHandle, SecretMaterial, SecretPurpose, SecretRef, SecretVersion,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

const META: &str = "wrap-meta.json";
const DATA: &str = "wrapped.json";
const KEY_PURPOSE: SecretPurpose = SecretPurpose::NativeWrappingKey;
const TTL: Duration = Duration::from_secs(15 * 60);

fn json<T: Serialize>(value: &T) -> Result<Vec<u8>, VaultError> {
    serde_json::to_vec(value).map_err(|_| VaultError::Integrity)
}
fn load<T: DeserializeOwned>(files: &PrivateFiles, name: &str) -> Result<Option<T>, VaultError> {
    files
        .read(name)?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(|_| VaultError::Integrity))
        .transpose()
}
fn reserve() -> SecretHandle {
    SecretHandle::new(SecretRef::generate(), SecretVersion::generate())
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WrapKeyMeta {
    key: SecretHandle,
    fingerprint: [u8; 32],
    provisioning: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WrappedBinding {
    key: SecretHandle,
    record: SecretHandle,
    purpose: AllowedPurpose,
}

impl WrappedBinding {
    pub(crate) fn handle(&self) -> SecretHandle {
        self.record.clone()
    }
    pub(crate) fn purpose(&self) -> SecretPurpose {
        self.purpose.into()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    binding: WrappedBinding,
    sealed: Sealed,
}

impl Entry {
    fn aad(binding: &WrappedBinding) -> Result<Vec<u8>, VaultError> {
        json(&("fyagent/native-wrap/record/v1", binding))
    }
    fn read(&self, key: &Key) -> Result<SecretMaterial, VaultError> {
        let mut plain = self.sealed.open(key, &Self::aad(&self.binding)?)?;
        SecretMaterial::from_native_input(std::mem::take(&mut *plain), self.binding.purpose.into())
            .map_err(|_| VaultError::Integrity)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Wrapped {
    key: SecretHandle,
    revision: u64,
    operation_id: String,
    entries: Vec<Entry>,
    tag: Option<Sealed>,
}

impl Wrapped {
    fn aad(&self) -> Result<Vec<u8>, VaultError> {
        json(&(
            "fyagent/native-wrap/index/v1",
            &self.key,
            self.revision,
            &self.operation_id,
            &self.entries,
        ))
    }
    fn verify(&self, meta: &WrapKeyMeta, key: &Key) -> Result<(), VaultError> {
        if self.key != meta.key
            || self.revision == 0
            || !self
                .tag
                .as_ref()
                .ok_or(VaultError::Integrity)?
                .open(key, &self.aad()?)?
                .is_empty()
        {
            return Err(VaultError::Integrity);
        }
        Ok(())
    }
    fn publish(
        mut self,
        files: &PrivateFiles,
        meta: &WrapKeyMeta,
        key: &Key,
        operation: &str,
    ) -> Result<Self, VaultError> {
        self.revision = self.revision.checked_add(1).ok_or(VaultError::Integrity)?;
        self.operation_id = operation.to_owned();
        self.tag = Some(Sealed::seal(key, &[], &self.aad()?)?);
        files.set(DATA, &json(&self)?)?;
        let actual: Self = load(files, DATA)?.ok_or(VaultError::Integrity)?;
        actual.verify(meta, key)?;
        Ok(actual)
    }
    fn item(&self, binding: &WrappedBinding) -> Result<&Entry, VaultError> {
        self.entries
            .iter()
            .find(|entry| entry.binding == *binding)
            .ok_or(VaultError::Missing)
    }
}

struct Cached {
    key: Key,
    handle: SecretHandle,
    since: Instant,
}

impl Cached {
    fn matches(&self, meta: &WrapKeyMeta) -> bool {
        self.since.elapsed() < TTL
            && self.handle == meta.key
            && bool::from(
                Sha256::digest(self.key.as_slice())
                    .as_slice()
                    .ct_eq(&meta.fingerprint),
            )
    }
}

pub(crate) struct WrapKeyStore<B> {
    root: PathBuf,
    native: B,
    cache: Mutex<Option<Cached>>,
}

impl<B: SecretBackend> WrapKeyStore<B> {
    pub(crate) fn new(root: PathBuf, native: B) -> Self {
        Self {
            root,
            native,
            cache: Mutex::new(None),
        }
    }
    pub(crate) fn lock(&self) {
        *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    pub(crate) fn lock_if_idle(&self) {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if cache.as_ref().is_some_and(|c| c.since.elapsed() >= TTL) {
            *cache = None;
        }
    }
    fn enroll(&self, files: &PrivateFiles, operation: &str) -> Result<WrapKeyMeta, VaultError> {
        let key: Key = Zeroizing::new(random()?);
        let meta = WrapKeyMeta {
            key: reserve(),
            fingerprint: Sha256::digest(key.as_slice()).into(),
            provisioning: Some(operation.into()),
        };
        let encoded = STANDARD.encode(key.as_slice()).into_bytes();
        let material = SecretMaterial::from_native_input(encoded, KEY_PURPOSE)?;
        files.set(META, &json(&meta)?)?;
        self.native.create_new(meta.key.secret_ref(), &material)?;
        Ok(meta)
    }
    fn key<'a>(
        &self,
        cache: &'a mut Option<Cached>,
        meta: &WrapKeyMeta,
        fresh: bool,
    ) -> Result<&'a Key, VaultError> {
        if fresh || !cache.as_ref().is_some_and(|c| c.matches(meta)) {
            *cache = None;
            let encoded = self
                .native
                .read(meta.key.secret_ref(), KEY_PURPOSE)
                .map_err(|error| match VaultError::from(error) {
                    VaultError::NativeMissing => VaultError::WrapKeyMissing,
                    e => e,
                })?;
            let mut bytes = Zeroizing::new(vec![0u8; encoded.as_bytes().len()]);
            let n = STANDARD
                .decode_slice(encoded.as_bytes(), &mut bytes)
                .map_err(|_| VaultError::WrapKeyMissing)?;
            if n != 32 {
                return Err(VaultError::WrapKeyMissing);
            }
            let mut key = Key::default();
            key.copy_from_slice(&bytes[..32]);
            let loaded = Cached {
                key,
                handle: meta.key.clone(),
                since: Instant::now(),
            };
            if !loaded.matches(meta) {
                return Err(VaultError::WrapKeyMissing);
            }
            *cache = Some(loaded);
        }
        Ok(&cache.as_ref().ok_or(VaultError::WrapKeyMissing)?.key)
    }
    pub(crate) fn revision(&self) -> Result<u64, VaultError> {
        if matches!(std::fs::symlink_metadata(&self.root),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
        {
            return Ok(0);
        }
        let files = PrivateFiles::open(&self.root)?;
        match (
            load::<WrapKeyMeta>(&files, META)?,
            load::<Wrapped>(&files, DATA)?,
        ) {
            (None, None) => Ok(0),
            (Some(meta), Some(data)) if meta.key == data.key => Ok(data.revision),
            (Some(meta), None) if meta.provisioning.is_some() => Ok(0),
            _ => Err(VaultError::WrapKeyMissing),
        }
    }
    #[cfg(test)]
    pub(crate) fn create_new(
        &self,
        operation_id: &str,
        expected_revision: u64,
        material: SecretMaterial,
    ) -> Result<WrappedBinding, VaultError> {
        self.create_with_admission(operation_id, expected_revision, material, |_| Ok(()))
    }
    pub(crate) fn create_with_admission(
        &self,
        operation_id: &str,
        expected_revision: u64,
        material: SecretMaterial,
        admit: impl FnOnce(&WrappedBinding) -> Result<(), VaultError>,
    ) -> Result<WrappedBinding, VaultError> {
        let purpose = AllowedPurpose::try_from(material.purpose())?;
        validate_operation(operation_id)?;
        let mut cache = self.cache.lock().map_err(|_| VaultError::Storage)?;
        let files = PrivateFiles::open(&self.root)?;
        let existing: Option<Wrapped> = load(&files, DATA)?;
        if existing.as_ref().map_or(0, |d| d.revision) != expected_revision
            || existing
                .as_ref()
                .is_some_and(|d| d.operation_id == operation_id)
        {
            return Err(VaultError::Stale);
        }
        let mut meta = match load::<WrapKeyMeta>(&files, META)? {
            Some(meta) => meta,
            None if existing.is_none() => self.enroll(&files, operation_id)?,
            None => return Err(VaultError::WrapKeyMissing),
        };
        let key = self.key(&mut cache, &meta, true)?;
        let mut data = match existing {
            Some(data) => {
                data.verify(&meta, key)?;
                data
            }
            None if meta.provisioning.as_deref() == Some(operation_id) => Wrapped {
                key: meta.key.clone(),
                revision: 0,
                operation_id: String::new(),
                entries: vec![],
                tag: None,
            },
            None => return Err(VaultError::Integrity),
        };
        let binding = WrappedBinding {
            key: meta.key.clone(),
            record: reserve(),
            purpose,
        };
        let sealed = Sealed::seal(key, material.as_bytes(), &Entry::aad(&binding)?)?;
        data.entries.push(Entry {
            binding: binding.clone(),
            sealed,
        });
        admit(&binding)?;
        let actual = data.publish(&files, &meta, key, operation_id)?;
        if !actual
            .item(&binding)?
            .read(key)?
            .ct_eq_slice(material.as_bytes())
        {
            return Err(VaultError::Integrity);
        }
        if meta.provisioning.take().is_some() {
            files.set(META, &json(&meta)?)?;
        }
        Ok(binding)
    }
    pub(crate) fn with_material<C: SecretMaterialCallback>(
        &self,
        binding: &WrappedBinding,
        purpose: SecretPurpose,
        callback: C,
    ) -> Result<C::Output, VaultError> {
        if AllowedPurpose::try_from(purpose)? != binding.purpose {
            return Err(VaultError::ForbiddenPurpose);
        }
        let mut cache = self.cache.lock().map_err(|_| VaultError::Storage)?;
        let files = PrivateFiles::open(&self.root)?;
        let meta: WrapKeyMeta = load(&files, META)?.ok_or(VaultError::WrapKeyMissing)?;
        if meta.key != binding.key {
            return Err(VaultError::Stale);
        }
        let data: Wrapped = load(&files, DATA)?.ok_or(VaultError::Integrity)?;
        let key = self.key(&mut cache, &meta, false)?;
        data.verify(&meta, key)?;
        let material = data.item(binding)?.read(key)?;
        Ok(callback.consume(material.as_bytes()))
    }
    pub(crate) fn remove(
        &self,
        operation_id: &str,
        expected_revision: u64,
        binding: &WrappedBinding,
    ) -> Result<(), VaultError> {
        validate_operation(operation_id)?;
        let mut cache = self.cache.lock().map_err(|_| VaultError::Storage)?;
        let files = PrivateFiles::open(&self.root)?;
        let meta: WrapKeyMeta = load(&files, META)?.ok_or(VaultError::WrapKeyMissing)?;
        let mut data: Wrapped = load(&files, DATA)?.ok_or(VaultError::Integrity)?;
        if meta.key != binding.key
            || data.revision != expected_revision
            || data.operation_id == operation_id
        {
            return Err(VaultError::Stale);
        }
        let key = self.key(&mut cache, &meta, true)?;
        data.verify(&meta, key)?;
        data.item(binding)?;
        data.entries.retain(|entry| entry.binding != *binding);
        data.publish(&files, &meta, key, operation_id)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::secret::{MaterialMatches, MemorySecretBackend};
    use std::fs;
    fn operation() -> String {
        uuid::Uuid::new_v4().to_string()
    }
    fn material(purpose: SecretPurpose) -> SecretMaterial {
        SecretMaterial::from_native_input(b"synthetic-inert".to_vec(), purpose).unwrap()
    }
    #[test]
    fn one_native_key_measured_reads_and_no_replacement_after_loss() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("wrap");
        let native = MemorySecretBackend::new();
        let backend = WrapKeyStore::new(root.clone(), native.clone());
        assert_eq!(backend.revision(), Ok(0));
        let api = SecretPurpose::CodexApiKey;
        let header = SecretPurpose::CustomHeaderSecret;
        assert_eq!(
            backend.create_new(
                &operation(),
                0,
                material(SecretPurpose::ManagedOAuthCredential)
            ),
            Err(VaultError::ForbiddenPurpose)
        );
        assert_eq!(native.operation_count(), 0);
        assert!(!root.exists());
        let first = backend.create_new(&operation(), 0, material(api)).unwrap();
        assert_eq!(native.operation_count(), 2); // Native create + readback.
        let second = backend
            .create_new(&operation(), 1, material(header))
            .unwrap();
        assert_eq!(native.operation_count(), 3); // One fresh read before each additional mutation.
        assert_eq!(first.key, second.key);
        assert_ne!(first.record, second.record);
        for _ in 0..4 {
            assert_eq!(
                backend.with_material(&first, api, MaterialMatches::new(b"synthetic-inert")),
                Ok(true)
            );
        }
        assert_eq!(native.operation_count(), 3);
        backend.lock();
        assert_eq!(
            backend.with_material(&first, api, MaterialMatches::new(b"synthetic-inert")),
            Ok(true)
        );
        assert_eq!(native.operation_count(), 4);
        backend.cache.lock().unwrap().as_mut().unwrap().since = Instant::now() - TTL;
        backend.lock_if_idle();
        assert!(backend.cache.lock().unwrap().is_none());
        assert_eq!(
            backend.with_material(&second, header, MaterialMatches::new(b"synthetic-inert")),
            Ok(true)
        );
        assert_eq!(native.operation_count(), 5);
        let images = || [META, DATA].map(|f| fs::read(root.join(f)).unwrap());
        let before = images();
        native.delete(first.key.secret_ref()).unwrap();
        let count = native.operation_count();
        assert_eq!(
            backend.create_new(&operation(), 2, material(api)),
            Err(VaultError::WrapKeyMissing)
        );
        assert_eq!(native.operation_count(), count + 1);
        assert_eq!(images(), before);
        assert!(!native.contains(first.key.secret_ref()));
        assert_eq!(
            backend.with_material(&first, api, MaterialMatches::new(b"synthetic-inert")),
            Err(VaultError::WrapKeyMissing)
        );
        let reopened = WrapKeyStore::new(root.clone(), native.clone());
        assert_eq!(
            reopened.remove(&operation(), 2, &second),
            Err(VaultError::WrapKeyMissing)
        );
        assert_eq!(images(), before);
        assert!(!native.contains(first.key.secret_ref()));
    }
    #[test]
    fn wrong_wrapping_key_missing_anchor_and_corruption_fail_closed() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("wrap");
        let native = MemorySecretBackend::new();
        let backend = WrapKeyStore::new(root.clone(), native.clone());
        let api = SecretPurpose::CodexApiKey;
        let first = backend.create_new(&operation(), 0, material(api)).unwrap();
        let second = backend.create_new(&operation(), 1, material(api)).unwrap();
        backend.remove(&operation(), 2, &second).unwrap();
        assert_eq!(backend.revision(), Ok(3));
        assert_eq!(
            backend.with_material(&second, api, MaterialMatches::new(b"synthetic-inert")),
            Err(VaultError::Missing)
        );
        let original = fs::read(root.join(DATA)).unwrap();
        let mut changed: serde_json::Value = serde_json::from_slice(&original).unwrap();
        changed["entries"][0]["binding"]["purpose"] = serde_json::json!("customHeaderSecret");
        fs::write(root.join(DATA), json(&changed).unwrap()).unwrap();
        assert_eq!(
            backend.create_new(&operation(), 3, material(api)),
            Err(VaultError::Integrity)
        );
        fs::write(root.join(DATA), &original).unwrap();
        let foreign =
            SecretMaterial::from_native_input(STANDARD.encode([1u8; 32]).into_bytes(), KEY_PURPOSE)
                .unwrap();
        native.replace(first.key.secret_ref(), &foreign).unwrap();
        assert_eq!(
            backend.create_new(&operation(), 3, material(api)),
            Err(VaultError::WrapKeyMissing)
        );
        assert!(native
            .read(first.key.secret_ref(), KEY_PURPOSE)
            .unwrap()
            .ct_eq_slice(foreign.as_bytes()));
        fs::remove_file(root.join(META)).unwrap();
        assert_eq!(
            backend.create_new(&operation(), 3, material(api)),
            Err(VaultError::WrapKeyMissing)
        );
        assert_eq!(fs::read(root.join(DATA)).unwrap(), original);
    }
    #[test]
    fn interrupted_enroll_never_silently_recreates_wrap_key() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("wrap");
        let native = MemorySecretBackend::new();
        let backend = WrapKeyStore::new(root.clone(), native.clone());
        native.set_mode(crate::services::secret::MemoryFailureMode::Unavailable);
        let first_op = operation();
        assert_eq!(
            backend.create_new(&first_op, 0, material(SecretPurpose::CodexApiKey)),
            Err(VaultError::NativeUnavailable)
        );
        let meta_before = fs::read(root.join(META)).unwrap();
        assert!(!root.join(DATA).exists());
        assert_eq!(backend.revision(), Ok(0));

        // Even after native recovers, missing key must surface WrapKeyMissing
        // and never overwrite the recorded wrap metadata or create a new key.
        native.set_mode(crate::services::secret::MemoryFailureMode::Healthy);
        let retry = backend.create_new(&first_op, 0, material(SecretPurpose::CodexApiKey));
        assert_eq!(retry, Err(VaultError::WrapKeyMissing));
        assert_eq!(fs::read(root.join(META)).unwrap(), meta_before);
        let meta: WrapKeyMeta = serde_json::from_slice(&meta_before).unwrap();
        assert!(!native.contains(meta.key.secret_ref()));
    }
}
