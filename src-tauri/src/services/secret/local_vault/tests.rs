use super::*;
use crate::services::secret::MaterialMatches;
use std::fs;
use tempfile::TempDir;

const PROVIDER: &[u8] = b"fixture-only-sensitive-header";
const API: SecretPurpose = SecretPurpose::CodexApiKey;
const HEADER: SecretPurpose = SecretPurpose::CustomHeaderSecret;
fn operation() -> String {
    uuid::Uuid::new_v4().to_string()
}
fn pass() -> Zeroizing<String> {
    Zeroizing::new("isolated synthetic phrase".to_owned())
}
fn wrong() -> Zeroizing<String> {
    Zeroizing::new("wrong synthetic phrase".to_owned())
}
fn material(purpose: SecretPurpose) -> SecretMaterial {
    SecretMaterial::from_native_input(PROVIDER.to_vec(), purpose).unwrap()
}
fn root() -> (TempDir, LocalEncryptedVaultBackend) {
    let temp = tempfile::tempdir().unwrap();
    let backend = LocalEncryptedVaultBackend::new(temp.path().join("vault"));
    (temp, backend)
}
fn opened() -> (TempDir, LocalEncryptedVaultBackend) {
    let (temp, backend) = root();
    assert_eq!(
        backend.create(&operation(), 0, pass(), true).unwrap().state,
        VaultState::Locked
    );
    assert_eq!(backend.unlock(pass()).unwrap().state, VaultState::Unlocked);
    (temp, backend)
}
fn reads(backend: &LocalEncryptedVaultBackend, binding: &VaultBinding) -> Result<bool, VaultError> {
    backend.with_material(binding, binding.purpose(), MaterialMatches::new(PROVIDER))
}

#[test]
fn reject_before_touching_storage_then_roundtrip_and_forget_on_restart() {
    let (_temp, backend) = root();
    assert_eq!(backend.status().unwrap().state, VaultState::Absent);
    assert_eq!(
        backend.create(&operation(), 0, pass(), false),
        Err(VaultError::ConfirmationRequired)
    );
    assert_eq!(
        backend.create(&operation(), 0, Zeroizing::new("短".repeat(11)), true),
        Err(VaultError::PassphraseTooShort)
    );
    for purpose in [
        SecretPurpose::ManagedOAuthCredential,
        SecretPurpose::SnapshotEncryptionKey,
        SecretPurpose::NativeWrappingKey,
    ] {
        assert_eq!(
            backend.create_new(&operation(), 0, material(purpose)),
            Err(VaultError::ForbiddenPurpose)
        );
    }
    assert!(!backend.root.exists());
    backend.create(&operation(), 0, pass(), true).unwrap();
    assert_eq!(
        backend.create_new(&operation(), 1, material(API)),
        Err(VaultError::Locked)
    );
    backend.unlock(pass()).unwrap();
    let key = backend.create_new(&operation(), 1, material(API)).unwrap();
    let header = backend
        .create_new(&operation(), 2, material(HEADER))
        .unwrap();
    assert_eq!(reads(&backend, &key), Ok(true));
    assert_eq!(reads(&backend, &header), Ok(true));
    assert_eq!(
        backend.with_material(&key, HEADER, MaterialMatches::new(PROVIDER)),
        Err(VaultError::ForbiddenPurpose)
    );
    assert_eq!(
        backend.create_new(&operation(), 2, material(API)),
        Err(VaultError::Stale)
    );
    let bindings = backend.prepare_reset().unwrap().bindings;
    assert_eq!(bindings, vec![key.clone(), header.clone()]);
    for file in fs::read_dir(&backend.root).unwrap() {
        let file = file.unwrap();
        assert!(matches!(
            file.file_name().to_str(),
            Some("writer.lock" | "security.json" | "vault.json")
        ));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
        let bytes = fs::read(file.path()).unwrap();
        for forbidden in [PROVIDER, pass().as_bytes()] {
            assert!(!bytes.windows(forbidden.len()).any(|w| w == forbidden));
        }
    }
    let restarted = LocalEncryptedVaultBackend::new(backend.root.clone());
    assert_eq!(reads(&restarted, &key), Err(VaultError::Locked));
    restarted.unlock(pass()).unwrap();
    assert_eq!(reads(&restarted, &key), Ok(true));
    assert_eq!(reads(&restarted, &header), Ok(true));
    restarted.remove(&operation(), 3, &key).unwrap();
    assert_eq!(reads(&backend, &key), Err(VaultError::Missing));
    assert_eq!(reads(&backend, &header), Ok(true));
    backend.lock();
    assert_eq!(reads(&backend, &header), Err(VaultError::Locked));
}

#[test]
fn cooldown_survives_restart_then_background_reads_do_not_extend_the_deadline() {
    let (_temp, mut backend) = root();
    backend.clock = || 1000;
    backend.create(&operation(), 0, pass(), true).unwrap();
    for n in 1..=5 {
        assert_eq!(backend.unlock(wrong()), Err(VaultError::WrongPassphrase));
        assert_eq!(
            backend.status().unwrap().retry_after_seconds,
            if n < 5 { 0 } else { 30 }
        );
    }
    let mut restarted = LocalEncryptedVaultBackend::new(backend.root.clone());
    restarted.clock = || 1029;
    assert_eq!(restarted.unlock(pass()), Err(VaultError::Cooldown));
    assert_eq!(restarted.status().unwrap().retry_after_seconds, 1);
    restarted.clock = || 1030;
    assert_eq!(restarted.unlock(wrong()), Err(VaultError::WrongPassphrase));
    assert_eq!(restarted.status().unwrap().retry_after_seconds, 60);
    restarted.clock = || 1090;
    restarted.unlock(pass()).unwrap();
    let binding = restarted
        .create_new(&operation(), 1, material(API))
        .unwrap();
    restarted.clock = || 1989;
    assert_eq!(reads(&restarted, &binding), Ok(true));
    assert_eq!(restarted.status().unwrap().idle_seconds, 900);
    restarted.clock = || 1990;
    restarted.lock_if_idle();
    assert_eq!(reads(&restarted, &binding), Err(VaultError::Locked));
    restarted.unlock(pass()).unwrap();
    restarted.set_idle_seconds(60).unwrap();
    restarted.clock = || 1994;
    restarted.user_activity();
    restarted.clock = || 2053;
    assert_eq!(reads(&restarted, &binding), Ok(true));
    restarted.clock = || 2054;
    assert_eq!(reads(&restarted, &binding), Err(VaultError::Locked));
}

#[test]
fn rotation_changes_only_wrapping_and_rejects_tampering() {
    let (_temp, backend) = opened();
    let binding = backend.create_new(&operation(), 1, material(API)).unwrap();
    let file = backend.root.join("vault.json");
    let parse = || serde_json::from_slice::<serde_json::Value>(&fs::read(&file).unwrap()).unwrap();
    let before = parse();
    let prior = LocalEncryptedVaultBackend::new(backend.root.clone());
    prior.unlock(pass()).unwrap();
    backend
        .change_passphrase(&operation(), 2, wrong(), true)
        .unwrap();
    assert_eq!(reads(&prior, &binding), Err(VaultError::Locked));
    let after = parse();
    assert_eq!(before["entries"], after["entries"]);
    assert_ne!(
        before["header"]["wrappedDek"],
        after["header"]["wrappedDek"]
    );
    assert_eq!(backend.unlock(pass()), Err(VaultError::WrongPassphrase));
    backend.unlock(wrong()).unwrap();
    assert_eq!(reads(&backend, &binding), Ok(true));
    let original = fs::read(&file).unwrap();
    for field in [
        "/entries/0/sealed/ciphertext/0",
        "/entries/0/binding/epoch",
        "/header/kdfParams/memoryKib",
        "/header/wrappedDek/ciphertext/0",
        "/manifest/nonce/0",
    ] {
        let mut changed = after.clone();
        let cell = changed.pointer_mut(field).unwrap();
        *cell = serde_json::json!(cell.as_u64().unwrap() ^ 1);
        fs::write(&file, serde_json::to_vec(&changed).unwrap()).unwrap();
        assert_eq!(reads(&backend, &binding), Err(VaultError::Integrity));
        fs::write(&file, &original).unwrap();
    }
    assert_eq!(reads(&backend, &binding), Err(VaultError::Locked));
}

#[test]
fn reset_and_recreation_invalidate_restored_bindings_even_after_metadata_rollback() {
    let (_temp, backend) = opened();
    let old = backend
        .create_new(&operation(), 1, material(HEADER))
        .unwrap();
    let stored_db_binding = serde_json::to_vec(&old).unwrap();
    let data = backend.root.join("vault.json");
    let guard = backend.root.join("security.json");
    let old_data = fs::read(&data).unwrap();
    let old_guard = fs::read(&guard).unwrap();
    let preview = backend.prepare_reset().unwrap();
    assert_eq!(preview.bindings, vec![old.clone()]);
    assert_eq!(
        backend.reset(&operation(), 2, &preview.confirmation_id, false),
        Err(VaultError::ConfirmationRequired)
    );
    assert_eq!(
        backend.reset(&operation(), 2, &preview.confirmation_id, true),
        Err(VaultError::ConfirmationRequired)
    );
    assert_eq!(fs::read(&data).unwrap(), old_data);
    backend.lock();
    let preview = backend.prepare_reset().unwrap();
    let status = backend
        .reset(
            &operation(),
            preview.expected_revision,
            &preview.confirmation_id,
            true,
        )
        .unwrap();
    assert_eq!(status.epoch, 2);
    assert_eq!(status.state, VaultState::Absent);
    assert!(!data.exists());
    let restart = LocalEncryptedVaultBackend::new(backend.root.clone());
    let restored: VaultBinding = serde_json::from_slice(&stored_db_binding).unwrap();
    assert_eq!(reads(&restart, &restored), Err(VaultError::Stale));
    restart
        .create(&operation(), status.revision, pass(), true)
        .unwrap();
    restart.unlock(pass()).unwrap();
    assert_eq!(reads(&restart, &restored), Err(VaultError::Stale));
    fs::write(&data, old_data).unwrap();
    assert_eq!(restart.unlock(pass()), Err(VaultError::Integrity));
    fs::write(&guard, old_guard).unwrap();
    assert_eq!(restart.unlock(pass()), Err(VaultError::Stale));
    fs::remove_file(&guard).unwrap();
    assert_eq!(restart.unlock(pass()), Err(VaultError::Integrity));
}

#[test]
fn exclusive_lease_and_stale_reset_prevent_interleaving() {
    let (_temp, backend) = opened();
    let preview = backend.prepare_reset().unwrap();
    let txn = Transaction::open(&backend.root).unwrap();
    assert!(matches!(
        Transaction::open(&backend.root),
        Err(VaultError::Busy)
    ));
    drop(txn);
    let key = backend.create_new(&operation(), 1, material(API)).unwrap();
    assert_eq!(
        backend.reset(&operation(), 2, &preview.confirmation_id, true),
        Err(VaultError::Stale)
    );
    assert_eq!(reads(&backend, &key), Ok(true));
}

#[test]
fn admission_fails_before_any_encrypted_entry_is_published() {
    let (_temp, backend) = opened();
    let before = fs::read(backend.root.join("vault.json")).unwrap();
    let mut generated = None;
    let result = backend.create_with_admission(&operation(), 1, material(HEADER), |binding| {
        generated = Some(binding.clone());
        Err(VaultError::Storage)
    });
    assert_eq!(result, Err(VaultError::Storage));
    assert_eq!(fs::read(backend.root.join("vault.json")).unwrap(), before);
    assert_eq!(
        reads(&backend, &generated.unwrap()),
        Err(VaultError::Missing)
    );
}

#[test]
fn state_diagnostics_local_lock_observation_never_creates_or_unlocks_storage() {
    let (dir, b) = root();
    assert_eq!(b.diagnostic_locked(), Some(true));
    assert!(!dir.path().join("vault").exists());
    let (_dir, b) = opened();
    let last = b.state().open.as_ref().unwrap().last_activity;
    assert_eq!(b.diagnostic_locked(), Some(false));
    {
        let state = b.state();
        assert_eq!(state.open.as_ref().unwrap().last_activity, last);
        assert_eq!(b.diagnostic_locked(), None);
    }
    b.lock();
    assert_eq!(b.diagnostic_locked(), Some(true));
}

#[test]
fn idle_timeout_survives_reopen_and_enforces_bounds() {
    let (_dir, mut backend) = root();
    backend.clock = || 10_000;
    backend.create(&operation(), 0, pass(), true).unwrap();
    backend.unlock(pass()).unwrap();
    let binding = backend.create_new(&operation(), 1, material(API)).unwrap();

    for invalid in [0, MIN_IDLE_SECONDS - 1, MAX_IDLE_SECONDS + 1] {
        assert_eq!(
            backend.set_idle_seconds(invalid),
            Err(VaultError::InvalidInput)
        );
    }
    assert_eq!(backend.status().unwrap().idle_seconds, 900);

    backend.set_idle_seconds(120).unwrap();
    assert_eq!(backend.status().unwrap().idle_seconds, 120);
    drop(backend);

    let mut reopened = LocalEncryptedVaultBackend::new(_dir.path().join("vault"));
    reopened.clock = || 10_000;
    assert_eq!(reopened.status().unwrap().idle_seconds, 120);
    let unlocked = reopened.unlock(pass()).unwrap();
    assert_eq!(unlocked.idle_seconds, 120);
    reopened.clock = || 10_119;
    assert_eq!(reads(&reopened, &binding), Ok(true));
    reopened.clock = || 10_120;
    assert_eq!(reads(&reopened, &binding), Err(VaultError::Locked));
}
