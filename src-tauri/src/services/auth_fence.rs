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
    // Only the OS-owned reservation proves that Codex projection has not begun.
    CodexReserved(Uuid),
    Transferring(Uuid),
    Replacing(Uuid),
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Anchor {
    installation: Uuid,
    epoch: u64,
    fingerprint: [u8; 32],
    state: State,
    // Only the OS vault may identify an orphan after a catalog rollback.
    // This handle never grants admission and is never copied into a backup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    handle: Option<SecretHandle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    replacement: Option<Replacement>,
    // An in-place refresh may switch banks before the SQL CAS fails. This
    // generation is usable only for disposing of the same suspended root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retirement_generation: Option<u64>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Replacement {
    previous: [u8; 32],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_retirement_generation: Option<u64>,
    previous_handle: SecretHandle,
    successor_handle: SecretHandle,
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

/// Use the same OS exclusion as File::lock, including with older clients.
/// The synchronous handle is held until the caller drops the file. Database
/// recovery and native handoff must fail fast rather than wait on a publisher.
#[cfg(target_os = "macos")]
pub(crate) fn lock_file(file: &std::fs::File, wait: bool) -> std::io::Result<()> {
    use rustix::fs::{flock, FlockOperation};
    let op = if wait {
        FlockOperation::LockExclusive
    } else {
        FlockOperation::NonBlockingLockExclusive
    };
    loop {
        match flock(file, op) {
            Err(rustix::io::Errno::INTR) => continue,
            result => return result.map_err(Into::into),
        }
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn lock_file(file: &std::fs::File, wait: bool) -> std::io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY},
        System::IO::OVERLAPPED,
    };
    let mut flags = LOCKFILE_EXCLUSIVE_LOCK;
    if !wait {
        flags |= LOCKFILE_FAIL_IMMEDIATELY;
    }
    let mut offset = OVERLAPPED::default();
    // SAFETY: The borrowed synchronous File and zero-offset OVERLAPPED live
    // throughout this call. Lock the entire range including an empty file.
    unsafe {
        LockFileEx(
            HANDLE(file.as_raw_handle()),
            flags,
            None,
            u32::MAX,
            u32::MAX,
            &mut offset,
        )
    }
    .map_err(|_| std::io::Error::other("authorization_lock_unavailable"))
}

#[test]
fn authority_guard_excludes_a_second_handle_until_release() {
    let dir = tempfile::tempdir().unwrap();
    let owner = open_authority_lock(dir.path()).unwrap();
    let second = open_authority_lock(dir.path()).unwrap();
    lock_file(&owner, true).unwrap();
    assert!(lock_file(&second, false).is_err());
    drop(owner);
    lock_file(&second, false).unwrap();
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

pub(crate) fn may_retire_generation<B: SecretBackend>(
    store: &SecretService<B>,
    row: &CredentialRecord,
    generation: u64,
) -> Result<bool, Error> {
    let mark = load::<_, Anchor>(store, &slot(&row.credential_id))?.ok_or(Error::Conflict)?;
    Ok(matches!(mark.state, State::Suspended | State::Deleted)
        && mark.fingerprint == binding(row)
        && mark.installation == current_in(store)?.installation
        && mark.epoch != 0
        && mark.retirement_generation == Some(generation)
        && row.generation.checked_add(1) == Some(generation))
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
        (None, Some(a))
            if state == State::Deleted
                && a.fingerprint == binding(subject)
                && a.replacement.is_none()
                && !matches!(a.state, State::Transferring(_) | State::CodexReserved(_)) => {}
        (None, Some(a))
            if allow_fresh_login
                && state == State::Suspended
                && a.state == State::Deleted
                && a.handle.is_none()
                && a.replacement.is_none() => {}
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
        handle: Some(subject.secret_handle.clone()),
        retirement_generation: old
            .as_ref()
            .filter(|a| state == State::Deleted && a.fingerprint == binding(subject))
            .and_then(|a| a.retirement_generation),
        state,
        replacement: None,
    };
    publish(store, &key, &mark, old.is_some())
}

/// Resolve a lost catalog row only against the OS-owned handoff receipt.
/// No native token is read, replaced or promoted. Suspension is durable
/// before clearing the pending receipt, including after a crash between writes.
pub(crate) fn suspend_missing_transfer<B: SecretBackend>(
    store: &SecretService<B>,
    proof: &SlotProof,
) -> Result<(), Error> {
    let key = slot(&proof.credential);
    let Some(mut mark) = load::<_, Anchor>(store, &key)? else {
        return Ok(());
    };
    let State::Transferring(nonce) = mark.state else {
        return Ok(());
    };
    if nonce != proof.receipt
        || mark.replacement.is_some()
        || mark.epoch == 0
        || mark.installation != current_in(store)?.installation
    {
        return Err(Error::Conflict);
    }
    mark.epoch = mark.epoch.checked_add(1).ok_or(Error::InvalidData)?;
    mark.state = State::Suspended;
    invalidate(store)?;
    publish(store, &key, &mark, true)
}

/// A confirmed new login may follow restoration of an older catalog with
/// no account row. The OS record remains the only source of the grant handles.
/// Keep it intact until all deletions succeed, so a crash can be retried.
pub(crate) fn retire_orphaned_grant<B: SecretBackend>(
    store: &SecretService<B>,
    id: &str,
    check: impl Fn(&SecretHandle) -> Result<(), Error>,
) -> Result<(), Error> {
    let key = slot(id);
    let Some(mut mark) = load::<_, Anchor>(store, &key)? else {
        return Ok(());
    };
    if mark.epoch == 0 || mark.installation != current_in(store)?.installation {
        return Err(Error::Conflict);
    }
    let handles = match (&mark.state, &mark.replacement, &mark.handle) {
        (State::Replacing(_), Some(proof), None) => {
            let mut handles = vec![&proof.previous_handle];
            if proof.previous_handle.secret_ref() != proof.successor_handle.secret_ref() {
                handles.push(&proof.successor_handle);
            }
            handles
        }
        (State::Transferring(_) | State::CodexReserved(_) | State::Replacing(_), _, _)
        | (_, Some(_), _) => return Err(Error::Stale),
        (_, None, Some(handle)) => vec![handle],
        (State::Deleted, None, None) => return Ok(()),
        (_, None, None) => return Err(Error::Conflict),
    };
    for handle in &handles {
        check(handle)?;
    }
    for handle in handles {
        if let Err(e) = store.delete_grant(handle) {
            if e.code() != SecretErrorCode::Missing {
                return Err(e.into());
            }
        }
    }
    mark.state = State::Deleted;
    mark.epoch = mark.epoch.checked_add(1).ok_or(Error::InvalidData)?;
    mark.replacement = None;
    mark.handle = None;
    mark.retirement_generation = None;
    invalidate(store)?;
    publish(store, &key, &mark, true)
}

/// The successor is inert until SQLite points at it and we have retired
/// the previous slot. This record is the only authority for either handle.
pub(crate) fn begin_replacement<B: SecretBackend>(
    store: &SecretService<B>,
    before: &CredentialRecord,
    next: &CredentialRecord,
) -> Result<State, Error> {
    stage_successor(store, before, next, false)
}

/// An ordinary exchange rotates in place. The root points to the previous
/// complete bank or the next one, never two separately deletable slots.
pub(crate) fn begin_rotation<B: SecretBackend>(
    store: &SecretService<B>,
    before: &CredentialRecord,
    next: &CredentialRecord,
) -> Result<(), Error> {
    stage_successor(store, before, next, true).map(|_| ())
}

fn stage_successor<B: SecretBackend>(
    store: &SecretService<B>,
    before: &CredentialRecord,
    next: &CredentialRecord,
    in_place: bool,
) -> Result<State, Error> {
    let key = slot(&before.credential_id);
    let old = load::<_, Anchor>(store, &key)?.ok_or(Error::Conflict)?;
    if old.fingerprint != binding(before)
        || old.installation != current_in(store)?.installation
        || old.replacement.is_some()
        || matches!(
            old.state,
            State::Deleted | State::Transferring(_) | State::CodexReserved(_) | State::Replacing(_)
        )
        || before.credential_id != next.credential_id
        || (before.secret_handle.secret_ref() == next.secret_handle.secret_ref()) != in_place
        || before.secret_handle.version() == next.secret_handle.version()
        || before.generation.checked_add(1) != Some(next.generation)
    {
        return Err(Error::Stale);
    }
    let mark = Anchor {
        installation: invalidate(store)?.installation,
        epoch: old.epoch.checked_add(1).ok_or(Error::InvalidData)?,
        fingerprint: binding(next),
        handle: None,
        state: State::Replacing(Uuid::new_v4()),
        retirement_generation: None,
        replacement: Some(Replacement {
            previous: binding(before),
            previous_retirement_generation: old.retirement_generation,
            previous_handle: before.secret_handle.clone(),
            successor_handle: next.secret_handle.clone(),
        }),
    };
    publish(store, &key, &mark, true)?;
    Ok(old.state)
}

/// Caller holds the authorization lease. Only immediate, positively observed
/// non-publication may restore the old state. A rollback seen on a later
/// startup cannot distinguish a crash from replay of an old business DB.
pub(crate) fn reconcile_replacement<B: SecretBackend>(
    store: &SecretService<B>,
    row: &CredentialRecord,
    not_published: Option<State>,
    verify: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
    let key = slot(&row.credential_id);
    let Some(mark) = load::<_, Anchor>(store, &key)? else {
        return Ok(());
    };
    let Some(pending) = mark.replacement.as_ref() else {
        return Ok(());
    };
    if !matches!(mark.state, State::Replacing(_))
        || mark.installation != current_in(store)?.installation
        || mark.epoch == 0
    {
        return Err(Error::Conflict);
    }
    let current = binding(row);
    let (retired, state) =
        if mark.fingerprint == current && pending.successor_handle == row.secret_handle {
            verify()?;
            (&pending.previous_handle, State::Active)
        } else if pending.previous == current && pending.previous_handle == row.secret_handle {
            (
                &pending.successor_handle,
                not_published.unwrap_or(State::Suspended),
            )
        } else {
            return Err(Error::Stale);
        };
    if retired.secret_ref() != row.secret_handle.secret_ref() {
        if let Err(error) = store.delete_grant(retired) {
            if error.code() != SecretErrorCode::Missing {
                return Err(error.into());
            }
        }
    } else if retired.version() == row.secret_handle.version() {
        return Err(Error::Conflict);
    }
    let next = Anchor {
        installation: invalidate(store)?.installation,
        epoch: mark.epoch.checked_add(1).ok_or(Error::InvalidData)?,
        fingerprint: current,
        handle: Some(row.secret_handle.clone()),
        retirement_generation: if state == State::Suspended
            && pending.previous == current
            && pending.successor_handle.secret_ref() == row.secret_handle.secret_ref()
        {
            row.generation.checked_add(1)
        } else if state == State::Suspended && pending.previous == current {
            pending.previous_retirement_generation
        } else {
            None
        },
        state,
        replacement: None,
    };
    publish(store, &key, &next, true)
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
    claim_once(
        store,
        token,
        Sha256::digest(version.as_str().as_bytes()).into(),
    )
}

/// An external client may have already rotated before handoff. Retrying a
/// non-published handoff must present the identical outgoing authorization.
/// A new login, owner, credential or generation cannot inherit this claim.
pub(crate) fn claim_native_rotation<B: SecretBackend>(
    store: &SecretService<B>,
    token: &str,
    current: &CredentialRecord,
) -> Result<(), Error> {
    let mut hash = Sha256::new();
    hash.update(b"fyagent/native-rotation/v1\0");
    hash.update(binding(current));
    claim_once(store, token, hash.finalize().into())
}

fn claim_once<B: SecretBackend>(
    store: &SecretService<B>,
    token: &str,
    version: [u8; 32],
) -> Result<(), Error> {
    let key = rotation_slot(token);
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

/// The database holds only a random receipt, never a verifier of a native
/// secret. A pending handoff survives SQLite restore, crashes and lost acks.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct SlotProof {
    pub receipt: Uuid,
    pub credential: String,
    pub binding: [u8; 32],
    pub fingerprint: String,
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct NativeSlot {
    pub active: Option<SlotProof>,
    pub pending: Option<SlotChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disconnected: Option<Uuid>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) enum SlotChange {
    Connect(SlotProof),
    Disconnect(Uuid),
}

fn opencode_key(provider: &str) -> SecretHandle {
    slot(&format!("opencode-slot-v1/{provider}"))
}

pub(crate) fn native_slot<B: SecretBackend>(
    store: &SecretService<B>,
    provider: &str,
) -> Result<NativeSlot, Error> {
    Ok(load(store, &opencode_key(provider))?.unwrap_or_default())
}

/// Called under the cross-process authorization lock. Check the old receipt
/// again in case another installation has replaced it.
pub(crate) fn commit_slot<B: SecretBackend>(
    store: &SecretService<B>,
    provider: &str,
    expected: &NativeSlot,
    next: &NativeSlot,
) -> Result<(), Error> {
    let key = opencode_key(provider);
    let old = load::<_, NativeSlot>(store, &key)?;
    if old.as_ref().unwrap_or(&NativeSlot::default()) != expected {
        return Err(Error::Stale);
    }
    publish(store, &key, next, old.is_some())
}
