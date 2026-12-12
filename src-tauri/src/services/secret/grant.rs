//! Logical OAuth grants. Every physical record remains an OS-vault item.
//! The caller holds the installation authority lease for the entire write.
//! A new, random AEAD key lives only in the final, atomic head. A crash
//! before publication leaves only unusable ciphertext in the inactive bank.
use super::{
    SecretBackend, SecretErrorCode, SecretHandle, SecretMaterial, SecretPurpose, SecretRef,
    SecretService, SecretServiceError as Error, MAX_SECRET_BYTES,
};
use base64::{engine::general_purpose::STANDARD_NO_PAD as B64, Engine};
use chacha20poly1305::{aead::AeadInPlace, KeyInit, XChaCha20Poly1305, XNonce};
use ring::rand::{SecureRandom, SystemRandom};
use zeroize::Zeroizing;

pub(crate) const MAX_GRANT_BYTES: usize = 16384;
const PURPOSE: SecretPurpose = SecretPurpose::ManagedOAuthCredential;
const PREFIX: &[u8] = b"fygrant1.";
const PART: usize = MAX_SECRET_BYTES / 4 * 3;
const BANK_LIMIT: usize = (MAX_GRANT_BYTES + 16).div_ceil(PART);

// The UTF-8 transport envelope is limited to the bank, length, key and nonce.
// Child names derive from the root. No stored data can point at a different
// parent or at an authorization fence.
struct Head {
    bank: u8,
    size: usize,
    key: Zeroizing<[u8; 32]>,
    nonce: [u8; 24],
}

impl Head {
    fn new(bank: u8, size: usize) -> Result<Self, Error> {
        let rng = SystemRandom::new();
        let mut key = Zeroizing::new([0; 32]);
        let mut nonce = [0; 24];
        rng.fill(&mut *key).map_err(|_| Error::internal())?;
        rng.fill(&mut nonce).map_err(|_| Error::internal())?;
        Ok(Self {
            bank,
            size,
            key,
            nonce,
        })
    }

    fn encode(&self) -> Result<SecretMaterial, Error> {
        let mut raw = Zeroizing::new([0; 59]);
        raw[0] = self.bank;
        raw[1..3].copy_from_slice(&(self.size as u16).to_be_bytes());
        raw[3..35].copy_from_slice(&*self.key);
        raw[35..].copy_from_slice(&self.nonce);
        let mut out = PREFIX.to_vec();
        out.resize(PREFIX.len() + 79, 0);
        B64.encode_slice(&*raw, &mut out[PREFIX.len()..])
            .map_err(|_| Error::internal())?;
        SecretMaterial::from_native_input(out, PURPOSE)
    }

    fn parse(bytes: &[u8]) -> Result<Option<Self>, Error> {
        let Some(encoded) = bytes.strip_prefix(PREFIX) else {
            return Ok(None);
        };
        let mut raw = Zeroizing::new([0; 60]);
        if encoded.len() != 79
            || B64
                .decode_slice(encoded, &mut *raw)
                .map_err(|_| Error::verify_failed())?
                != 59
        {
            return Err(Error::verify_failed());
        }
        let size = u16::from_be_bytes([raw[1], raw[2]]) as usize;
        if raw[0] > 1 || !(MAX_SECRET_BYTES + 1..=MAX_GRANT_BYTES).contains(&size) {
            return Err(Error::verify_failed());
        }
        let mut key = Zeroizing::new([0; 32]);
        key.copy_from_slice(&raw[3..35]);
        let mut nonce = [0; 24];
        nonce.copy_from_slice(&raw[35..59]);
        Ok(Some(Self {
            bank: raw[0],
            size,
            key,
            nonce,
        }))
    }
}

fn open_parts(
    backend: &impl SecretBackend,
    root: &SecretRef,
    head: &Head,
) -> Result<Zeroizing<Vec<u8>>, Error> {
    let mut bytes = Zeroizing::new(Vec::with_capacity(head.size + 16));
    for i in 0..(head.size + 16).div_ceil(PART) {
        let value = backend.read(&root.grant_part(head.bank, i), PURPOSE)?;
        let start = bytes.len();
        B64.decode_vec(value.as_bytes(), &mut bytes)
            .map_err(|_| Error::verify_failed())?;
        if bytes.len() - start != (head.size + 16 - start).min(PART) {
            return Err(Error::verify_failed());
        }
    }
    XChaCha20Poly1305::new((&*head.key).into())
        .decrypt_in_place(
            XNonce::from_slice(&head.nonce),
            root.as_str().as_bytes(),
            &mut *bytes,
        )
        .map_err(|_| Error::verify_failed())?;
    Ok(bytes)
}

pub(super) fn open(
    backend: &impl SecretBackend,
    root: &SecretRef,
    bytes: &[u8],
) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
    Head::parse(bytes)?
        .map(|head| open_parts(backend, root, &head))
        .transpose()
}

fn store_grant(
    backend: &impl SecretBackend,
    root: &SecretRef,
    mut bytes: Zeroizing<Vec<u8>>,
    replace: bool,
) -> Result<(), Error> {
    if bytes.len() > MAX_GRANT_BYTES
        || bytes.first() != Some(&b'{')
        || bytes.contains(&0)
        || std::str::from_utf8(&bytes).is_err()
    {
        return Err(Error::invalid_input());
    }
    if bytes.len() <= MAX_SECRET_BYTES {
        let item = SecretMaterial::from_native_input(std::mem::take(&mut bytes), PURPOSE)?;
        return if replace {
            backend.replace(root, &item)
        } else {
            backend.create_new(root, &item)
        };
    }
    let bank = match backend.read(root, PURPOSE) {
        Ok(_) if !replace => return Err(Error::already_exists()),
        Ok(old) => Head::parse(old.as_bytes())?.map_or(0, |h| 1 - h.bank),
        Err(e) if !replace && e.code() == SecretErrorCode::Missing => 0,
        Err(e) => return Err(e),
    };
    let head = Head::new(bank, bytes.len())?;
    XChaCha20Poly1305::new((&*head.key).into())
        .encrypt_in_place(
            XNonce::from_slice(&head.nonce),
            root.as_str().as_bytes(),
            &mut *bytes,
        )
        .map_err(|_| Error::write_failed())?;
    for (i, part) in bytes.chunks(PART).enumerate() {
        let slot = root.grant_part(bank, i);
        let item = SecretMaterial::from_native_input(B64.encode(part).into_bytes(), PURPOSE)?;
        match backend.create_new(&slot, &item) {
            Err(e) if e.code() == SecretErrorCode::AlreadyExists => {
                backend.replace(&slot, &item)?
            }
            result => result?,
        }
    }
    // Read and authenticate all pieces before making the old grant unreachable.
    open_parts(backend, root, &head)?;
    let item = head.encode()?;
    if replace {
        backend.replace(root, &item)?
    } else {
        backend.create_new(root, &item)?
    }
    if !backend.read(root, PURPOSE)?.ct_eq_slice(item.as_bytes()) {
        return Err(Error::verify_failed());
    }
    Ok(())
}

impl<B: SecretBackend> SecretService<B> {
    pub(crate) fn create_grant(
        &self,
        handle: &SecretHandle,
        bytes: Zeroizing<Vec<u8>>,
    ) -> Result<(), Error> {
        store_grant(self.native_backend(), handle.secret_ref(), bytes, false)
    }
    pub(crate) fn replace_grant(
        &self,
        old: &SecretHandle,
        next: &SecretHandle,
        bytes: Zeroizing<Vec<u8>>,
    ) -> Result<(), Error> {
        if old.secret_ref() != next.secret_ref() || old.version() == next.version() {
            return Err(Error::invalid_input());
        }
        store_grant(self.native_backend(), old.secret_ref(), bytes, true)
    }
    pub(crate) fn delete_grant(&self, handle: &SecretHandle) -> Result<(), Error> {
        let root = handle.secret_ref();
        let backend = self.native_backend();
        // Retire the sole decryption key first. A repeat can finish cleaning
        // up the two bounded banks even if the head was already removed.
        let removed = backend.delete(root);
        if let Err(e) = &removed {
            if e.code() != SecretErrorCode::Missing {
                return removed;
            }
        }
        for bank in 0..=1 {
            for i in 0..BANK_LIMIT {
                if let Err(e) = backend.delete(&root.grant_part(bank, i)) {
                    if e.code() != SecretErrorCode::Missing {
                        return Err(e);
                    }
                }
            }
        }
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::secret::{MaterialMatches, MemorySecretBackend};

    fn bytes(value: char, size: usize) -> Zeroizing<Vec<u8>> {
        let mut result = vec![value as u8; size];
        result[0] = b'{';
        result[size - 1] = b'}';
        Zeroizing::new(result)
    }

    #[test]
    fn interrupted_rotations_reveal_exactly_one_complete_generation() {
        let mut saw_new = false;
        for n in 0..40 {
            let backend = MemorySecretBackend::new();
            let store = SecretService::new(backend.clone());
            let root = store.reserve();
            store
                .create_grant(&root, bytes('1', MAX_GRANT_BYTES))
                .unwrap();
            let next = root.rotate();
            store.replace_grant(&root, &next, bytes('2', 5000)).unwrap();
            let target = next.rotate();
            backend.interrupt_after(n);
            let published = store.replace_grant(&next, &target, bytes('3', MAX_GRANT_BYTES));
            if published.is_ok() {
                assert!(saw_new);
                return;
            }
            let restarted = SecretService::new(backend.clone());
            let is_old = restarted
                .with_material(&next, PURPOSE, MaterialMatches::new(&bytes('2', 5000)))
                .unwrap();
            let is_new = restarted
                .with_material(
                    &target,
                    PURPOSE,
                    MaterialMatches::new(&bytes('3', MAX_GRANT_BYTES)),
                )
                .unwrap();
            assert_ne!(is_old, is_new);
            saw_new |= is_new;
        }
        panic!("missing success after all fault sites");
    }

    #[test]
    fn altered_or_cross_account_parts_fail_closed_and_cleanup_can_resume() {
        let backend = MemorySecretBackend::new();
        let store = SecretService::new(backend.clone());
        let (a, b) = (store.reserve(), store.reserve());
        store.create_grant(&a, bytes('a', 5000)).unwrap();
        store.create_grant(&b, bytes('b', 5000)).unwrap();
        let root = a.secret_ref();
        let slot = root.grant_part(0, 1);
        assert!(SecretRef::parse(slot.as_str()).is_err());
        let foreign = backend
            .read(&b.secret_ref().grant_part(0, 1), PURPOSE)
            .unwrap();
        backend.replace(&slot, &foreign).unwrap();
        assert!(store
            .with_material(&a, PURPOSE, MaterialMatches::new(&bytes('a', 5000)))
            .is_err());
        backend.interrupt_after(1);
        assert!(store.delete_grant(&a).is_err());
        assert!(!backend.contains(root));
        assert!(backend.contains(&slot));
        assert!(matches!(store.delete_grant(&a),Err(e) if e.code()==SecretErrorCode::Missing));
        assert!(!backend.contains(&slot));
        assert!(store
            .with_material(&b, PURPOSE, MaterialMatches::new(&bytes('b', 5000)))
            .unwrap());
    }
}

#[test]
fn legacy_single_slot_grant_survives_upgrade_and_can_shrink() {
    use crate::services::secret::{MaterialMatches, MemorySecretBackend};
    let store = SecretService::new(MemorySecretBackend::new());
    let old = br#"{"legacy":true}"#;
    let h = store
        .create(
            SecretMaterial::from_native_input(old.to_vec(), PURPOSE).unwrap(),
            PURPOSE,
        )
        .unwrap()
        .handle();
    let next = h.rotate();
    let large = Zeroizing::new(format!(r#"{{"grant":"{}"}}"#, "a".repeat(4000)).into_bytes());
    store.replace_grant(&h, &next, large.clone()).unwrap();
    assert!(store
        .with_material(&next, PURPOSE, MaterialMatches::new(&large))
        .unwrap());
    let last = next.rotate();
    store
        .replace_grant(&next, &last, Zeroizing::new(old.to_vec()))
        .unwrap();
    assert!(store
        .with_material(&last, PURPOSE, MaterialMatches::new(old))
        .unwrap());
}
