//! OS-backed authorization continuity. No database or backup is an authority.
//! A pending exchange survives cancellation and process death. Only the code
//! holding its fresh nonce can turn it into a usable grant again.
use super::managed_auth::{CredentialRecord, ManagedAuthCoreError as Error};
use super::secret::{
    DecodeSecret, SecretBackend, SecretErrorCode, SecretHandle, SecretMaterial, SecretPurpose,
    SecretRef, SecretService, SecretVersion,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const PURPOSE: SecretPurpose = SecretPurpose::AuthorizationFence;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SecurityStamp {
    installation: Uuid,
    revision: Uuid,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum State {
    Active,
    Exchanging(Uuid),
    Cooling {
        retry_at: i64,
        attempts: u8,
        server: bool,
    },
    Suspended,
    Deleted,
    Transferring(Uuid),
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Anchor {
    installation: Uuid,
    epoch: u64,
    fingerprint: [u8; 32],
    state: State,
}

fn slot(key: &str) -> SecretHandle {
    let mut hash = Sha256::new();
    hash.update(b"fyagent/authorization/v1\0");
    hash.update(key.as_bytes());
    SecretHandle::new(
        SecretRef::authority(&hash.finalize().into()),
        SecretVersion::generate(),
    )
}

/// All publishers, including database recovery, share this native file.
pub(crate) fn open_authority_lock(dir: &std::path::Path) -> Result<std::fs::File, Error> {
    use std::fs::File;
    std::fs::create_dir_all(dir).map_err(|_| Error::Io)?;
    let path = dir.join("authorization-v1.lock");
    if path.is_symlink() {
        return Err(Error::Conflict);
    }
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|_| Error::Io)?;
    Ok(lock)
}

pub(crate) fn binding(c: &CredentialRecord) -> [u8; 32] {
    let mut h = Sha256::new();
    for part in [
        c.credential_id.as_str(),
        c.identity_id.as_str(),
        c.provider.as_str(),
        c.purpose.as_str(),
        c.consumer.map(|v| v.as_str()).unwrap_or_default(),
        c.legacy_account_id.as_str(),
        c.secret_handle.secret_ref().as_str(),
        c.secret_handle.version().as_str(),
        c.refresh_owner.as_str(),
    ] {
        h.update((part.len() as u64).to_be_bytes());
        h.update(part.as_bytes());
    }
    h.update(c.generation.to_be_bytes());
    h.update(c.authenticated_at.to_be_bytes());
    h.finalize().into()
}

fn load<B: SecretBackend, T: serde::de::DeserializeOwned>(
    store: &SecretService<B>,
    handle: &SecretHandle,
) -> Result<Option<T>, Error> {
    match store.with_material(
        handle,
        PURPOSE,
        DecodeSecret::new(|raw: &[u8]| serde_json::from_slice::<T>(raw)),
    ) {
        Ok(v) => v.map(Some).map_err(|_| Error::InvalidData),
        Err(e) if e.code() == SecretErrorCode::Missing => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn publish<B: SecretBackend, T: Serialize + serde::de::DeserializeOwned + Eq>(
    store: &SecretService<B>,
    handle: &SecretHandle,
    value: &T,
    exists: bool,
) -> Result<(), Error> {
    let bytes = serde_json::to_vec(value).map_err(|_| Error::InvalidData)?;
    let material = SecretMaterial::from_native_input(bytes, PURPOSE)?;
    if exists {
        store.replace_reserved(handle, &handle.rotate(), material, PURPOSE)?;
    } else {
        store.create_reserved(handle, material, PURPOSE)?;
    }
    if load::<_, T>(store, handle)?.as_ref() != Some(value) {
        return Err(Error::SecretUnavailable);
    }
    Ok(())
}

fn global() -> SecretHandle {
    slot("global")
}

pub(crate) fn current_in<B: SecretBackend>(
    store: &SecretService<B>,
) -> Result<SecurityStamp, Error> {
    load(store, &global())?.ok_or(Error::SecretMissing)
}

fn invalidate<B: SecretBackend>(store: &SecretService<B>) -> Result<SecurityStamp, Error> {
    let key = global();
    let old = load::<_, SecurityStamp>(store, &key)?;
    let next = SecurityStamp {
        installation: old.map(|s| s.installation).unwrap_or_else(Uuid::new_v4),
        revision: Uuid::new_v4(),
    };
    publish(store, &key, &next, old.is_some())?;
    Ok(next)
}

pub(crate) fn require<B: SecretBackend>(
    store: &SecretService<B>,
    credential: &CredentialRecord,
    state: State,
) -> Result<(), Error> {
    if read_state(store, credential)? != state {
        return Err(Error::Conflict);
    }
    Ok(())
}

pub(crate) fn read_state<B: SecretBackend>(
    store: &SecretService<B>,
    credential: &CredentialRecord,
) -> Result<State, Error> {
    let mark =
        load::<_, Anchor>(store, &slot(&credential.credential_id))?.ok_or(Error::Conflict)?;
    if mark.installation != current_in(store)?.installation
        || mark.epoch == 0
        || mark.fingerprint != binding(credential)
    {
        return Err(Error::Conflict);
    }
    Ok(mark.state)
}

/// Caller holds the installer-wide authorization lock for the full CAS and
/// local publication. Never hold the file lock across a network exchange.
pub(crate) fn advance<B: SecretBackend>(
    store: &SecretService<B>,
    subject: &CredentialRecord,
    before: Option<(&CredentialRecord, State)>,
    state: State,
    allow_fresh_login: bool,
) -> Result<(), Error> {
    let key = slot(&subject.credential_id);
    let old = load::<_, Anchor>(store, &key)?;
    match (before, &old) {
        (Some((c, s)), Some(a))
            if a.fingerprint == binding(c)
                && a.state == s
                && a.installation == current_in(store)?.installation => {}
        (None, None) => {}
        (None, Some(a)) if state == State::Deleted && a.fingerprint == binding(subject) => {}
        (None, Some(_)) if allow_fresh_login && state == State::Active => {}
        _ => return Err(Error::Stale),
    }
    let epoch = old
        .as_ref()
        .map_or(0, |x| x.epoch)
        .checked_add(1)
        .ok_or(Error::InvalidData)?;
    let mark = Anchor {
        installation: invalidate(store)?.installation,
        epoch,
        fingerprint: binding(subject),
        state,
    };
    publish(store, &key, &mark, old.is_some())
}

/// Keep a one-way claim for each distinct rotating grant outside exports and
/// SQLite. Never use an account ID alone to recognize a native token rotation:
/// two sign-ins by the same member can have different authorized consumers.
/// This marker contains neither the token nor a portable issuer identifier.
pub(crate) fn claim_rotation<B: SecretBackend>(
    store: &SecretService<B>,
    token: &str,
    version: &SecretVersion,
) -> Result<(), Error> {
    let key = rotation_slot(token);
    let version: [u8; 32] = Sha256::digest(version.as_str().as_bytes()).into();
    match load::<_, [u8; 32]>(store, &key)? {
        None => publish(store, &key, &version, false),
        Some(previous) if previous == version => Ok(()),
        Some(_) => Err(Error::Conflict),
    }
}

fn rotation_slot(token: &str) -> SecretHandle {
    let mut digest = Sha256::new();
    digest.update(b"fyagent/rotation-claim/v1\0");
    digest.update(token.as_bytes());
    SecretHandle::new(
        SecretRef::authority(&digest.finalize().into()),
        SecretVersion::generate(),
    )
}

pub(crate) fn refuse_claimed<B: SecretBackend>(
    store: &SecretService<B>,
    token: &str,
) -> Result<(), Error> {
    if load::<_, [u8; 32]>(store, &rotation_slot(token))?.is_some() {
        return Err(Error::Conflict);
    }
    Ok(())
}
