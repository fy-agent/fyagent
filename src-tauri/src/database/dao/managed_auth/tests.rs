#![cfg(test)]
use crate::services::managed_auth::{
    stable_credential_id, stable_identity_id, ManagedAuthProvider,
};
use crate::services::secret::{SecretRef, SecretVersion};

use super::*;

pub(crate) fn new_credential(db: &Database) -> NewCredential {
    let now = 1_750_000_000;
    let provider = ManagedAuthProvider::Openai;
    let purpose = CredentialPurpose::ProxyUpstream;
    let consumer = Some(ManagedAuthConsumer::FyagentProxy);
    let legacy_account_id = "legacy-account".to_string();
    let identity_id = stable_identity_id(provider, "subject", "");
    let credential_id = stable_credential_id(provider, purpose, consumer, &legacy_account_id);
    let _ = db;
    NewCredential {
        identity: IdentityRecord {
            identity_id: identity_id.clone(),
            provider,
            provider_subject: "subject".to_string(),
            provider_tenant: String::new(),
            login: "person@example.com".to_string(),
            display_name: None,
            avatar_url: None,
            created_at: now,
            updated_at: now,
        },
        credential: CredentialRecord {
            credential_id,
            identity_id,
            provider,
            purpose,
            consumer,
            legacy_account_id,
            secret_handle: SecretHandle::new(SecretRef::generate(), SecretVersion::generate()),
            refresh_owner: RefreshOwner::Fyagent,
            generation: 1,
            access_expires_at: None,
            status: CredentialStatus::Provisioning,
            authenticated_at: now,
            refreshed_at: None,
            migration_id: Some("migration".to_string()),
            created_at: now,
            updated_at: now,
        },
    }
}

#[test]
fn provisioning_is_idempotent_and_does_not_set_default() {
    let db = Database::memory().expect("db");
    let input = new_credential(&db);
    let first = db
        .managed_auth_begin_provisioning(&input)
        .expect("provision");
    let second = db
        .managed_auth_begin_provisioning(&input)
        .expect("idempotent");
    assert_eq!(first.credential_id, second.credential_id);
    assert_eq!(first.status, CredentialStatus::Provisioning);
    assert_eq!(
        db.managed_auth_get_default(
            input.credential.provider,
            input.credential.purpose,
            input.credential.consumer,
        )
        .expect("default"),
        None
    );
}

#[test]
fn default_is_explicit_after_ready() {
    let db = Database::memory().expect("db");
    let input = new_credential(&db);
    let credential_id = input.credential.credential_id.clone();
    let version = input.credential.secret_handle.version().clone();
    db.managed_auth_begin_provisioning(&input)
        .expect("provision");
    assert!(db
        .managed_auth_mark_ready(
            &credential_id,
            1,
            &version,
            CredentialStatus::Ready,
            1_750_000_001,
        )
        .expect("ready"));
    assert!(db
        .managed_auth_set_default(
            input.credential.provider,
            input.credential.purpose,
            input.credential.consumer,
            &credential_id,
            1_750_000_002,
        )
        .expect("set default"));
    assert_eq!(
        db.managed_auth_get_default(
            input.credential.provider,
            input.credential.purpose,
            input.credential.consumer,
        )
        .expect("default")
        .as_deref(),
        Some(credential_id.as_str())
    );
}

#[test]
fn reconcile_secret_rejects_stale_generation_and_keeps_refresh_owner() {
    let db = Database::memory().expect("db");
    let input = new_credential(&db);
    let credential_id = input.credential.credential_id.clone();
    let version = input.credential.secret_handle.version().clone();
    db.managed_auth_begin_provisioning(&input)
        .expect("provision");
    assert!(db
        .managed_auth_mark_ready(
            &credential_id,
            1,
            &version,
            CredentialStatus::Ready,
            1_750_000_001,
        )
        .expect("ready"));
    assert!(!db
        .managed_auth_reconcile_secret(
            &credential_id,
            2,
            1,
            &version,
            CredentialStatus::Ready,
            1_750_000_002,
        )
        .expect("stale"));
    let current = db
        .managed_auth_get_credential(&credential_id)
        .expect("read")
        .expect("present");
    assert_eq!(current.generation, 1);
    assert_eq!(current.refresh_owner, RefreshOwner::Fyagent);
}

#[test]
fn list_migrations_returns_upserted_rows() {
    let db = Database::memory().expect("db");
    db.managed_auth_upsert_migration(&MigrationRecord {
        migration_id: "legacy-codex-oauth-v2".to_string(),
        source_kind: "codex_oauth_v2".to_string(),
        source_hash: "abc".to_string(),
        status: MigrationStatus::Prepared,
        reason_code: None,
        backup_name: None,
        created_at: 1,
        updated_at: 1,
        completed_at: None,
    })
    .expect("upsert");
    let rows = db.managed_auth_list_migrations().expect("list");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].migration_id, "legacy-codex-oauth-v2");
}
