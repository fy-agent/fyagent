#![cfg(test)]
use super::*;

use crate::services::secret::{MemoryFailureMode, MemorySecretBackend};

use tempfile::tempdir;

fn service_with_memory() -> (ManagedAuthService<MemorySecretBackend>, tempfile::TempDir) {
    let dir = tempdir().expect("tempdir");
    let db = Arc::new(Database::memory().expect("db"));
    let service = ManagedAuthService::new(
        db,
        SecretService::new(MemorySecretBackend::new()),
        dir.path().to_path_buf(),
    );
    (service, dir)
}

struct TestHome(Option<std::ffi::OsString>);

impl TestHome {
    fn set(path: &std::path::Path) -> Self {
        let previous = std::env::var_os("FYAGENT_TEST_HOME");
        let guard = Self(previous);
        std::env::set_var("FYAGENT_TEST_HOME", path);
        assert_eq!(crate::config::get_home_dir(), path);
        guard
    }
}

impl Drop for TestHome {
    fn drop(&mut self) {
        match self.0.take() {
            Some(value) => std::env::set_var("FYAGENT_TEST_HOME", value),
            None => std::env::remove_var("FYAGENT_TEST_HOME"),
        }
    }
}

fn service_with_shared_memory() -> (
    ManagedAuthService<MemorySecretBackend>,
    tempfile::TempDir,
    MemorySecretBackend,
) {
    let dir = tempdir().expect("tempdir");
    let db = Arc::new(Database::memory().expect("db"));
    let backend = MemorySecretBackend::new();
    let service = ManagedAuthService::new(
        db,
        SecretService::new(backend.clone()),
        dir.path().to_path_buf(),
    );
    (service, dir, backend)
}

include!("../../removal_tests.rs");

mod codex_handoff_tests {
    include!("../../codex_handoff_tests.rs");
}

fn sample_input(legacy: &str, token: &str, make_default: bool) -> LegacyCredentialInput {
    LegacyCredentialInput {
        migration_id: Some(CODEX_MIGRATION_ID),
        provider: ManagedAuthProvider::Openai,
        purpose: CredentialPurpose::ProxyUpstream,
        consumer: Some(ManagedAuthConsumer::FyagentProxy),
        legacy_account_id: legacy.to_string(),
        provider_subject: "workspace-subject".to_string(),
        provider_tenant: String::new(),
        login: "person@example.com".to_string(),
        display_name: None,
        avatar_url: None,
        access_token: None,
        refresh_token: Some(Zeroizing::new(token.to_string())),
        id_token: None,
        access_expires_at: None,
        desired_status: CredentialStatus::Ready,
        refresh_owner: RefreshOwner::Fyagent,
        authenticated_at: 1_700_000_000,
        make_default,
    }
}

fn assert_reauthentication_replaces_existing_proxy_grant(previous_status: CredentialStatus) {
    let (service, _dir) = service_with_memory();
    let mut original = sample_input("proxy_upstream:workspace-subject", "refresh-before", true);
    original.migration_id = None;
    original.access_token = Some(Zeroizing::new("access-before".into()));
    let before = service.provision_legacy_credential(original).unwrap();
    if previous_status != CredentialStatus::Ready {
        service
            .repository
            .set_status(&before.credential_id, previous_status, 1_700_000_030)
            .unwrap();
    }
    let before = service
        .repository
        .get_credential(&before.credential_id)
        .unwrap()
        .unwrap();

    let mut renewed = sample_input("proxy_upstream:workspace-subject", "refresh-after", true);
    renewed.migration_id = None;
    renewed.access_token = Some(Zeroizing::new("access-after".into()));
    renewed.authenticated_at = 1_700_000_060;
    renewed.access_expires_at = Some(1_700_003_660);
    let after = service
        .provision_legacy_credential(renewed)
        .expect("a fresh login grant must replace the prior proxy grant");
    let bundle = service.readback_bundle(&after.secret_handle).unwrap();

    assert_eq!(after.identity_id, before.identity_id);
    assert_eq!(after.credential_id, before.credential_id);
    assert_eq!(after.refresh_owner, RefreshOwner::Fyagent);
    assert_eq!(after.status, CredentialStatus::Ready);
    assert!(after.generation > before.generation);
    assert_eq!(after.authenticated_at, 1_700_000_060);
    assert_eq!(after.access_expires_at, Some(1_700_003_660));
    assert_eq!(bundle.expires_at(), after.access_expires_at);
    assert_eq!(bundle.access_token(), Some("access-after"));
    assert_eq!(bundle.refresh_token(), Some("refresh-after"));
    assert!(!same_proxy_lineage(&before, &after));
}

fn opencode_input(legacy: &str) -> LegacyCredentialInput {
    LegacyCredentialInput {
        migration_id: None,
        provider: ManagedAuthProvider::Openai,
        purpose: CredentialPurpose::OpencodeProvider,
        consumer: Some(ManagedAuthConsumer::Opencode),
        legacy_account_id: legacy.to_string(),
        provider_subject: "opencode-subject".to_string(),
        provider_tenant: String::new(),
        login: "opencode@example.com".to_string(),
        display_name: None,
        avatar_url: None,
        access_token: Some(Zeroizing::new("at-opencode".to_string())),
        refresh_token: Some(Zeroizing::new("rt-opencode".to_string())),
        id_token: None,
        access_expires_at: None,
        desired_status: CredentialStatus::Ready,
        refresh_owner: RefreshOwner::Fyagent,
        authenticated_at: 1_700_000_000,
        make_default: false,
    }
}

mod opencode_cases;
mod reauthentication;
