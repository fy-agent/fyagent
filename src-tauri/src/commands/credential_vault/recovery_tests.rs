//! Reopen a real SQLite database and a separate on-disk vault. Only the
//! OS keystore is simulated so the native write can be interrupted safely.
use super::*;
use crate::services::secret::{
    local_vault::LocalEncryptedVaultBackend, MemoryFailureMode, MemorySecretBackend, SecretService,
};
use std::path::Path;
const PHRASE: &str = "isolated recovery test only";
const MARKER: &str = "vault-only-synthetic-recovery";
fn op() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn open(dir: &Path, backend: &MemorySecretBackend) -> Database {
    let mut db = Database::memory().unwrap();
    let path = dir.join("business.db");
    if !path.exists() {
        db.conn
            .lock()
            .unwrap()
            .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
            .unwrap();
    }
    db.conn = std::sync::Mutex::new(rusqlite::Connection::open(path).unwrap());
    db.credential_stores.local = Arc::new(LocalEncryptedVaultBackend::new(dir.join("local")));
    db.provider_secrets = SecretService::new(Box::new(backend.clone()));
    db
}
fn unlock(db: &Database) -> VaultOverview {
    act(
        db,
        VaultAction::Unlock {
            passphrase: PHRASE.into(),
        },
    )
    .unwrap()
}
fn create_copy(db: &Database, backend: &MemorySecretBackend) -> String {
    backend.set_mode(MemoryFailureMode::Unavailable);
    let revision = db.credential_stores.local.status().unwrap().revision;
    act(
        db,
        VaultAction::Create {
            operation_id: op(),
            revision,
            passphrase: PHRASE.into(),
            risk_acknowledged: true,
        },
    )
    .unwrap();
    let revision = unlock(db).vault.revision;
    let id = op();
    let save = serde_json::from_value(serde_json::json!({
        "kind":"saveOnly","operationId":id,"revision":revision,
        "request":{"name":"Local isolated copy","baseUrl":"https://example.invalid/v1",
        "apiKey":MARKER,"modelId":"model-a"}
    }))
    .unwrap();
    let status = act(db, save).unwrap();
    assert_eq!(status.vault.entries, 1);
    assert!(!serde_json::to_string(&status).unwrap().contains(MARKER));
    backend.set_mode(MemoryFailureMode::Healthy);
    format!("local-{id}")
}

#[test]
fn vault506_restored_business_database_cannot_offer_a_retired_binding_after_recreation() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let backend = MemorySecretBackend::new();
    let db = open(dir, &backend);
    let old = create_copy(&db, &backend);
    let frozen = dir.join("before.db");
    db.conn
        .lock()
        .unwrap()
        .execute("VACUUM INTO ?1", [frozen.to_str().unwrap()])
        .unwrap();
    assert!(!std::fs::read(&frozen)
        .unwrap()
        .windows(MARKER.len())
        .any(|w| w == MARKER.as_bytes()));
    let preview = act(&db, VaultAction::PrepareReset).unwrap().reset.unwrap();
    assert_eq!(preview.provider_ids.as_slice(), std::slice::from_ref(&old));
    act(
        &db,
        VaultAction::Reset {
            operation_id: op(),
            revision: preview.expected_revision,
            confirmation_id: preview.confirmation_id,
            acknowledged: true,
        },
    )
    .unwrap();
    drop(db);
    std::fs::copy(frozen, dir.join("business.db")).unwrap();
    let db = open(dir, &backend);
    let new = create_copy(&db, &backend);
    let status = overview(&db, None).unwrap();
    let retired = db.get_provider_by_id(&old, "codex").unwrap().unwrap();
    assert!(ProviderCredentials::resolve(&db, "codex", &retired).is_err());
    assert!(act(
        &db,
        VaultAction::Migrate {
            operation_id: op(),
            revision: status.vault.revision,
            provider_id: old.clone()
        }
    )
    .is_err());
    assert_eq!(
        db.credential_stores.local.status().unwrap().revision,
        status.vault.revision
    );
    assert!(status
        .connections
        .iter()
        .any(|r| r.provider_id == new && r.can_migrate));
    assert!(!status
        .connections
        .iter()
        .any(|r| r.provider_id == old && r.can_migrate));
}

#[test]
fn vault506_reopens_the_same_migration_before_and_after_switch_without_replacing_its_target() {
    for (interrupt, restore) in [(3, true), (2, false), (3, false)] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let backend = MemorySecretBackend::new();
        let db = open(dir, &backend);
        let id = create_copy(&db, &backend);
        let revision = overview(&db, None).unwrap().vault.revision;
        let operation = op();
        let migrate = || VaultAction::Migrate {
            operation_id: operation.clone(),
            revision,
            provider_id: id.clone(),
        };
        let before = dir.join("before.db");
        if restore {
            db.conn
                .lock()
                .unwrap()
                .execute("VACUUM INTO ?1", [before.to_str().unwrap()])
                .unwrap();
        }
        backend.interrupt_after(interrupt);
        assert!(matches!(act(&db, migrate()), Err(E::NativeUnavailable)));
        let pending = db
            .credential_stores
            .local
            .pending_migration()
            .unwrap()
            .unwrap();
        assert!(backend.contains(pending.target.secret_ref()));
        assert_eq!(db.credential_stores.local.status().unwrap().entries, 1);
        if restore {
            assert_eq!(connections(&db).unwrap()[0].0.storage, "native");
        }
        drop(db);
        if restore {
            std::fs::copy(before, dir.join("business.db")).unwrap();
        }
        let db = open(dir, &backend);
        let reopened = unlock(&db);
        let resume = reopened.pending_migration.as_ref().unwrap();
        assert_eq!(resume.operation_id, operation);
        assert_eq!(resume.provider_id, id);
        assert_eq!(resume.revision, revision);
        assert_eq!(
            reopened.connections[0].storage,
            if interrupt == 2 || restore {
                "localVault"
            } else {
                "native"
            }
        );
        if restore {
            // An explicit resume must verify the existing destination first.
            // A failed read cannot change either reference or delete the copy.
            backend.interrupt_after(0);
            assert_eq!(act(&db, migrate()).err(), Some(E::NativeUnavailable));
            assert_eq!(connections(&db).unwrap()[0].0.storage, "localVault");
            assert_eq!(db.credential_stores.local.status().unwrap().entries, 1);
        }
        let verified = act(&db, migrate()).unwrap();
        assert!(verified.pending_migration.is_none());
        assert_eq!(verified.vault.entries, 0);
        assert_eq!(verified.connections[0].storage, "native");
        assert!(!serde_json::to_string(&verified).unwrap().contains(MARKER));
        let rows = connections(&db).unwrap();
        assert!(rows[0].1.handle == pending.target);
        db.credential_stores.local.lock();
        let p = db.get_provider_by_id(&id, "codex").unwrap().unwrap();
        let resolved = ProviderCredentials::resolve(&db, "codex", &p).unwrap();
        assert!(
            resolved
                .settings_config
                .pointer("/auth/OPENAI_API_KEY")
                .and_then(serde_json::Value::as_str)
                == Some(MARKER)
        );
    }
}
