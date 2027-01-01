#![cfg(test)]
use super::*;
use crate::services::managed_auth::{
    CredentialPurpose, CredentialStatus, LegacyCredentialInput, ManagedAuthConsumer,
    ManagedAuthSecretBundle, ManagedAuthSecretBundleParts, RefreshOwner,
};
use crate::services::secret::{MemorySecretBackend, SecretService};
use std::sync::Arc;

pub(crate) struct Fixture {
    pub(crate) state: AppState,
    pub(crate) account_id: String,
    pub(crate) home: tempfile::TempDir,
    previous_home: Option<std::ffi::OsString>,
    previous_data_home: Option<std::ffi::OsString>,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let previous_home = std::env::var_os("FYAGENT_TEST_HOME");
        let previous_data_home = std::env::var_os("XDG_DATA_HOME");
        std::env::set_var("FYAGENT_TEST_HOME", home.path());
        assert_eq!(crate::config::get_home_dir(), home.path());
        std::env::set_var("XDG_DATA_HOME", home.path().join(".local/share"));
        crate::settings::reload_settings().unwrap();
        let db = Arc::new(Database::memory().unwrap());
        let auth = Arc::new(ManagedAuthService::new(
            db.clone(),
            SecretService::new(MemorySecretBackend::new()),
            home.path().join("vault-meta"),
        ));
        let credential = auth
            .provision_legacy_credential(LegacyCredentialInput {
                migration_id: None,
                provider: ManagedAuthProvider::Openai,
                purpose: CredentialPurpose::ProxyUpstream,
                consumer: Some(ManagedAuthConsumer::FyagentProxy),
                legacy_account_id: "subscription-plan".into(),
                provider_subject: "subscription-plan".into(),
                provider_tenant: format!("member-v2:{}", "a".repeat(64)),
                login: "fixture@example.test".into(),
                display_name: None,
                avatar_url: None,
                access_token: None,
                refresh_token: Some(zeroize::Zeroizing::new("synthetic-refresh".into())),
                id_token: None,
                access_expires_at: None,
                desired_status: CredentialStatus::Ready,
                refresh_owner: RefreshOwner::Fyagent,
                authenticated_at: 1_700_000_000,
                make_default: false,
            })
            .unwrap();
        let bundle = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
            credential_id: credential.credential_id.clone(),
            provider: ManagedAuthProvider::Openai,
            generation: credential.generation + 1,
            access_token: Some("synthetic-access".into()),
            refresh_token: Some("synthetic-refresh".into()),
            id_token: None,
            token_type: Some("Bearer".into()),
            granted_scopes: vec![],
            issued_at: Some(chrono::Utc::now().timestamp()),
            expires_at: Some(chrono::Utc::now().timestamp() + 3600),
        })
        .unwrap();
        assert!(auth
            .replace_bundle_cas(
                &credential.credential_id,
                credential.generation,
                RefreshOwner::Fyagent,
                bundle
            )
            .unwrap());
        let account_id = credential.identity_id.clone();
        set_workbuddy_subscription_auth_for_test(Some(auth));
        let state = AppState::new(db);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        tauri::async_runtime::block_on(async {
            let mut global = state.db.get_global_proxy_config().await.unwrap();
            global.listen_address = "127.0.0.1".into();
            global.listen_port = port;
            state.db.update_global_proxy_config(global).await.unwrap();
        });
        Self {
            state,
            account_id,
            home,
            previous_home,
            previous_data_home,
        }
    }

    pub(crate) fn request(&self) -> super::super::types::SaveWorkBuddySubscriptionRequest {
        super::super::types::SaveWorkBuddySubscriptionRequest {
            consent_id: Some(crate::services::experimental_subscriptions::grant_for_test(
                &self.state.db,
                &self.account_id,
                "workbuddy",
            )),
            account_id: self.account_id.clone(),
            model_id: "probe-model".into(),
            expected_revision: None,
            expected_binding_version: None,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        tauri::async_runtime::block_on(self.state.proxy_service.stop()).ok();
        set_workbuddy_subscription_auth_for_test(None);
        if let Some(value) = self.previous_data_home.take() {
            std::env::set_var("XDG_DATA_HOME", value);
        } else {
            std::env::remove_var("XDG_DATA_HOME");
        }
        if let Some(value) = self.previous_home.take() {
            std::env::set_var("FYAGENT_TEST_HOME", value);
        } else {
            std::env::remove_var("FYAGENT_TEST_HOME");
        }
        crate::settings::reload_settings().unwrap();
    }
}

#[test]
#[serial_test::serial]
fn workbuddy_subscription_plan_previews_without_publishing_and_reads_exact_source() {
    let fixture = Fixture::new();
    let draft = prepare_subscription(&fixture.state, fixture.request()).unwrap();
    assert!(load_record(&fixture.state.db).unwrap().is_none());
    assert!(!fixture.home.path().join(".workbuddy/models.json").exists());
    assert!(!tauri::async_runtime::block_on(
        fixture.state.proxy_service.is_running()
    ));
    let _guard = super::super::write_lock().blocking_lock();
    commit_subscription_locked(&fixture.state, &draft).unwrap();
    let readback = read_subscription_source(&fixture.state).unwrap();
    assert_eq!(readback.source, Some(draft.target_source()));
    assert!(readback.revision.is_some());
    assert_eq!(
        commit_subscription_locked(&fixture.state, &draft)
            .unwrap_err()
            .code(),
        WorkBuddySubscriptionErrorCode::Stale
    );
    let path = fixture.home.path().join(".workbuddy/models.json");
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    value["models"][0]["apiKey"] = serde_json::json!("external-api-key");
    std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let overwritten = read_subscription_source(&fixture.state).unwrap();
    assert!(overwritten.source.is_none());
    assert_eq!(
        overwritten.binding_version,
        Some(draft.target_source().binding_version)
    );
    let mut retry = fixture.request();
    retry.expected_revision = overwritten.revision;
    retry.expected_binding_version = overwritten.binding_version;
    assert!(prepare_subscription(&fixture.state, retry).is_ok());
    value["models"] = serde_json::json!([]);
    std::fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(read_subscription_source(&fixture.state)
        .unwrap()
        .source
        .is_none());
}

#[test]
#[serial_test::serial]
fn workbuddy_subscription_plan_compensates_each_failure_and_preserves_backup() {
    for point in [
        SubscriptionFaultPoint::FileCommit,
        SubscriptionFaultPoint::BindingCommit,
        SubscriptionFaultPoint::Readback,
    ] {
        let fixture = Fixture::new();
        let paths = super::super::config::current_paths();
        std::fs::create_dir_all(&paths.directory).unwrap();
        let original = br#"{"unknown":true,"models":[{"id":"keep","url":"https://example.test/v1","apiKey":"old"}]}"#;
        std::fs::write(&paths.models, original).unwrap();
        std::fs::write(&paths.backup, b"unrelated old backup").unwrap();
        let mut request = fixture.request();
        request.expected_revision = super::super::config::load_readonly_config_at(&paths)
            .unwrap()
            .revision;
        let draft = prepare_subscription(&fixture.state, request).unwrap();
        SUBSCRIPTION_FAULT.with(|slot| *slot.borrow_mut() = Some(point));
        let _guard = super::super::write_lock().blocking_lock();
        assert_eq!(
            commit_subscription_locked(&fixture.state, &draft)
                .unwrap_err()
                .code(),
            WorkBuddySubscriptionErrorCode::Internal
        );
        assert!(!tauri::async_runtime::block_on(
            fixture.state.proxy_service.is_running()
        ));
        assert_eq!(std::fs::read(&paths.models).unwrap(), original);
        assert_eq!(
            std::fs::read(&paths.backup).unwrap(),
            b"unrelated old backup"
        );
        assert!(load_record(&fixture.state.db).unwrap().is_none());
    }
}

#[test]
#[serial_test::serial]
fn workbuddy_subscription_plan_failed_first_publication_restores_absence() {
    let fixture = Fixture::new();
    let draft = prepare_subscription(&fixture.state, fixture.request()).unwrap();
    SUBSCRIPTION_FAULT.with(|slot| *slot.borrow_mut() = Some(SubscriptionFaultPoint::Readback));
    let _guard = super::super::write_lock().blocking_lock();
    assert_eq!(
        commit_subscription_locked(&fixture.state, &draft)
            .unwrap_err()
            .code(),
        WorkBuddySubscriptionErrorCode::Internal
    );
    assert!(!fixture.home.path().join(".workbuddy/models.json").exists());
    assert!(load_record(&fixture.state.db).unwrap().is_none());
}

#[test]
#[serial_test::serial]
fn workbuddy_subscription_plan_rejects_external_edits_and_binding_drift() {
    let fixture = Fixture::new();
    let draft = prepare_subscription(&fixture.state, fixture.request()).unwrap();
    let paths = super::super::config::current_paths();
    std::fs::create_dir_all(&paths.directory).unwrap();
    std::fs::write(&paths.models, b"[]").unwrap();
    assert_eq!(
        validate_subscription_draft(&fixture.state, &draft)
            .unwrap_err()
            .code(),
        WorkBuddySubscriptionErrorCode::Stale
    );
    assert!(super::super::config::compensate_subscription_files(
        &paths,
        &draft.before,
        None,
        &draft.published
    )
    .is_err());
    assert_eq!(std::fs::read(&paths.models).unwrap(), b"[]");
    std::fs::remove_file(&paths.models).unwrap();
    save_record(&fixture.state.db, &draft.record).unwrap();
    assert_eq!(
        validate_subscription_draft(&fixture.state, &draft)
            .unwrap_err()
            .code(),
        WorkBuddySubscriptionErrorCode::Stale
    );
}
#[test]
#[serial_test::serial]
fn workbuddy_subscription_plan_partial_compensation_preserves_external_edit() {
    let fixture = Fixture::new();
    let draft = prepare_subscription(&fixture.state, fixture.request()).unwrap();
    SUBSCRIPTION_FAULT.with(|slot| *slot.borrow_mut() = Some(SubscriptionFaultPoint::ExternalEdit));
    let _guard = super::super::write_lock().blocking_lock();
    assert_eq!(
        commit_subscription_locked(&fixture.state, &draft)
            .unwrap_err()
            .code(),
        WorkBuddySubscriptionErrorCode::RecoveryRequired
    );
    assert_eq!(
        std::fs::read(fixture.home.path().join(".workbuddy/models.json")).unwrap(),
        b"[]"
    );
    assert!(load_record(&fixture.state.db).unwrap().is_none());
    assert!(read_subscription_source(&fixture.state)
        .unwrap()
        .source
        .is_none());
}
#[test]
#[cfg(target_os = "macos")]
#[serial_test::serial]
fn workbuddy_subscription_restore_precommit_edit_is_preserved() {
    for existing in [false, true] {
        let fixture = Fixture::new();
        let paths = super::super::config::current_paths();
        let mut request = fixture.request();
        if existing {
            std::fs::create_dir_all(&paths.directory).unwrap();
            std::fs::write(&paths.models, b"[]").unwrap();
            request.expected_revision = super::super::config::load_readonly_config_at(&paths)
                .unwrap()
                .revision;
        }
        let draft = prepare_subscription(&fixture.state, request).unwrap();
        SUBSCRIPTION_FAULT.with(|slot| *slot.borrow_mut() = Some(SubscriptionFaultPoint::Readback));
        super::super::config::arm_subscription_restore_external_edit(
            b"external-before-restore".to_vec(),
        );
        let _guard = super::super::write_lock().blocking_lock();
        assert_eq!(
            commit_subscription_locked(&fixture.state, &draft)
                .unwrap_err()
                .code(),
            WorkBuddySubscriptionErrorCode::RecoveryRequired
        );
        assert_eq!(
            std::fs::read(&paths.models).unwrap(),
            b"external-before-restore"
        );
        assert!(load_record(&fixture.state.db).unwrap().is_none());
    }
}
#[test]
#[serial_test::serial]
fn workbuddy_subscription_binding_cas_preserves_concurrent_lifecycle_change() {
    let fixture = Fixture::new();
    let draft = prepare_subscription(&fixture.state, fixture.request()).unwrap();
    SUBSCRIPTION_FAULT
        .with(|slot| *slot.borrow_mut() = Some(SubscriptionFaultPoint::BindingConcurrent));
    let _guard = super::super::write_lock().blocking_lock();
    assert_eq!(
        commit_subscription_locked(&fixture.state, &draft)
            .unwrap_err()
            .code(),
        WorkBuddySubscriptionErrorCode::RecoveryRequired
    );
    let record = load_record(&fixture.state.db).unwrap().unwrap();
    assert_eq!(record.status, STATUS_ACCOUNT_UNAVAILABLE);
    assert_eq!(record.version, draft.record.version + 1);
    assert!(!record.connected);
    assert!(!fixture.home.path().join(".workbuddy/models.json").exists());
}
