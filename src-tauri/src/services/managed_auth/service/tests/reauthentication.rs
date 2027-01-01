#![cfg(test)]
use super::*;

#[test]
fn refreshed_grant_zeroizes_all_original_tokens() {
    let mut grant = RefreshedGrant {
        access_token: "access-test".into(),
        refresh_token: Some("refresh-test".into()),
        id_token: Some("id-test".into()),
        expires_in: Some(3600),
    };
    grant.zeroize();
    assert!(grant.access_token.is_empty());
    assert!(grant.refresh_token.as_deref().is_none_or(str::is_empty));
    assert!(grant.id_token.as_deref().is_none_or(str::is_empty));
    assert_eq!(grant.expires_in, Some(3600));
}

#[test]
fn provisioning_persists_secret_ref_before_native_create_and_recovers() {
    let (service, _dir) = service_with_memory();
    let credential = service
        .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", true))
        .expect("provision");
    assert_eq!(credential.status, CredentialStatus::Ready);
    assert!(service
        .repository()
        .get_credential(&credential.credential_id)
        .expect("read")
        .is_some());
    let bundle = service
        .readback_bundle(&credential.secret_handle)
        .expect("readback");
    assert_eq!(bundle.refresh_token(), Some("refresh-value"));
    assert_eq!(
        service
            .repository()
            .get_default(
                ManagedAuthProvider::Openai,
                CredentialPurpose::ProxyUpstream,
                Some(ManagedAuthConsumer::FyagentProxy),
            )
            .expect("default")
            .as_deref(),
        Some(credential.credential_id.as_str())
    );
}

#[test]
fn reauthentication_replaces_existing_ready_proxy_grant() {
    assert_reauthentication_replaces_existing_proxy_grant(CredentialStatus::Ready);
}

#[test]
fn reauthentication_replaces_existing_expired_proxy_grant() {
    assert_reauthentication_replaces_existing_proxy_grant(CredentialStatus::RequiresReauth);
}

#[test]
fn reauthentication_stales_prior_admitted_lineage_without_refresh() {
    let (service, _dir) = service_with_memory();
    let mut original = sample_input("proxy_upstream:workspace-subject", "refresh-before", true);
    original.migration_id = None;
    original.access_token = Some(Zeroizing::new("access-before".into()));
    let before = service.provision_legacy_credential(original).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let admitted = runtime
        .block_on(
            service.resolve_credential_access_with(before, None, |_, _| async {
                Ok(RefreshedGrant {
                    access_token: "admitted-access".into(),
                    refresh_token: Some("admitted-refresh".into()),
                    id_token: None,
                    expires_in: Some(3600),
                })
            }),
        )
        .expect("admit");
    assert_eq!(admitted.credential.authenticated_at, 1_700_000_000);
    let mut renewed = sample_input("proxy_upstream:workspace-subject", "refresh-after", true);
    renewed.migration_id = None;
    renewed.access_token = Some(Zeroizing::new("access-after".into()));
    renewed.authenticated_at = admitted.credential.authenticated_at;
    let after = service
        .provision_legacy_credential(renewed)
        .expect("reauth");
    assert!(after.authenticated_at > admitted.credential.authenticated_at);
    assert!(!same_proxy_lineage(&admitted.credential, &after));
    let error = runtime
        .block_on(
            service.resolve_credential_access_with(admitted.credential, None, |_, _| async {
                panic!("prior login must not refresh")
            }),
        )
        .expect_err("stale lineage");
    assert!(matches!(error, ManagedAuthCoreError::Stale));
}

#[test]
fn reauthentication_does_not_take_over_native_refresh_owner() {
    let (service, _dir) = service_with_memory();
    let mut original = sample_input("proxy_upstream:workspace-subject", "refresh-native", true);
    original.migration_id = None;
    original.refresh_owner = RefreshOwner::CodexNative;
    let before = service.provision_legacy_credential(original).unwrap();
    let mut renewed = sample_input("proxy_upstream:workspace-subject", "refresh-takeover", true);
    renewed.migration_id = None;
    renewed.access_token = Some(Zeroizing::new("access-takeover".into()));
    renewed.authenticated_at = 1_700_000_060;
    let error = service
        .provision_legacy_credential(renewed)
        .expect_err("native owner");
    assert!(matches!(error, ManagedAuthCoreError::Conflict));
    let current = service
        .repository
        .get_credential(&before.credential_id)
        .unwrap()
        .unwrap();
    let bundle = service.readback_bundle(&current.secret_handle).unwrap();
    assert_eq!(current.refresh_owner, RefreshOwner::CodexNative);
    assert_eq!(current.generation, before.generation);
    assert_eq!(current.authenticated_at, before.authenticated_at);
    assert_eq!(bundle.refresh_token(), Some("refresh-native"));
}

#[test]
fn migration_repeat_does_not_replace_existing_grant() {
    let (service, _dir) = service_with_memory();
    let first = service
        .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", true))
        .unwrap();
    let mut repeated = sample_input("legacy-credential", "refresh-replaced", true);
    repeated.access_token = Some(Zeroizing::new("access-replaced".into()));
    repeated.authenticated_at = 1_700_000_999;
    let error = service
        .provision_legacy_credential(repeated)
        .expect_err("migration repeat");
    assert!(matches!(error, ManagedAuthCoreError::Stale));
    let current = service
        .repository
        .get_credential(&first.credential_id)
        .unwrap()
        .unwrap();
    let bundle = service.readback_bundle(&current.secret_handle).unwrap();
    assert_eq!(current.generation, first.generation);
    assert_eq!(current.authenticated_at, first.authenticated_at);
    assert_eq!(current.status, CredentialStatus::Ready);
    assert_eq!(current.refresh_owner, RefreshOwner::Fyagent);
    assert_eq!(bundle.refresh_token(), Some("refresh-value"));
    assert_eq!(bundle.access_token(), None);
}

#[test]
fn recover_after_create_without_mark_ready() {
    let (service, _dir) = service_with_memory();
    let input = sample_input("legacy-credential", "refresh-value", false);
    let reserved = service.secrets.reserve();
    let identity_id = stable_identity_id(
        input.provider,
        &input.provider_subject,
        &input.provider_tenant,
    );
    let credential_id = stable_credential_id(
        input.provider,
        input.purpose,
        input.consumer,
        &input.legacy_account_id,
    );
    let now = 1_700_000_000;
    let stored = service
        .repository
        .begin_provisioning(&NewCredential {
            identity: IdentityRecord {
                identity_id: identity_id.clone(),
                provider: input.provider,
                provider_subject: input.provider_subject.clone(),
                provider_tenant: input.provider_tenant.clone(),
                login: input.login.clone(),
                display_name: None,
                avatar_url: None,
                created_at: now,
                updated_at: now,
            },
            credential: CredentialRecord {
                credential_id: credential_id.clone(),
                identity_id,
                provider: input.provider,
                purpose: input.purpose,
                consumer: input.consumer,
                legacy_account_id: input.legacy_account_id.clone(),
                secret_handle: reserved.clone(),
                refresh_owner: RefreshOwner::Fyagent,
                generation: 1,
                access_expires_at: None,
                status: CredentialStatus::Provisioning,
                authenticated_at: now,
                refreshed_at: None,
                migration_id: Some(CODEX_MIGRATION_ID.to_string()),
                created_at: now,
                updated_at: now,
            },
        })
        .expect("insert provisioning");
    let bundle = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
        credential_id: stored.credential_id.clone(),
        provider: stored.provider,
        generation: 1,
        access_token: None,
        refresh_token: Some("refresh-value".to_string()),
        id_token: None,
        token_type: None,
        granted_scopes: Vec::new(),
        issued_at: Some(now),
        expires_at: None,
    })
    .expect("bundle");
    service
        .secrets
        .create_grant(&reserved, bundle.encode().expect("encode"))
        .expect("native create");
    fence::advance(&service.secrets, &stored, None, GrantState::Active, false)
        .expect("independent grant committed before crash");
    service.recover_credentials().expect("recover");
    let recovered = service
        .repository
        .get_credential(&credential_id)
        .expect("read")
        .expect("present");
    assert_eq!(recovered.status, CredentialStatus::Ready);
}

#[test]
fn cas_rejects_stale_generation() {
    let (service, _dir) = service_with_memory();
    let credential = service
        .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", false))
        .expect("provision");
    let next = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
        credential_id: credential.credential_id.clone(),
        provider: credential.provider,
        generation: 2,
        access_token: Some("access-2".to_string()),
        refresh_token: Some("refresh-2".to_string()),
        id_token: None,
        token_type: None,
        granted_scopes: Vec::new(),
        issued_at: None,
        expires_at: None,
    })
    .expect("bundle");
    assert!(service
        .replace_bundle_cas(&credential.credential_id, 1, RefreshOwner::Fyagent, next,)
        .expect("cas"));
    let stale = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
        credential_id: credential.credential_id.clone(),
        provider: credential.provider,
        generation: 2,
        access_token: Some("access-stale".to_string()),
        refresh_token: Some("refresh-stale".to_string()),
        id_token: None,
        token_type: None,
        granted_scopes: Vec::new(),
        issued_at: None,
        expires_at: None,
    })
    .expect("stale bundle");
    assert!(!service
        .replace_bundle_cas(&credential.credential_id, 1, RefreshOwner::Fyagent, stale,)
        .expect("stale cas"));
    let current = service
        .repository
        .get_credential(&credential.credential_id)
        .expect("read")
        .expect("present");
    assert_eq!(current.generation, 2);
    let bundle = service
        .readback_bundle(&current.secret_handle)
        .expect("readback");
    assert_eq!(bundle.refresh_token(), Some("refresh-2"));
}

#[test]
fn resolver_rejects_native_refresh_owner() {
    let (service, _dir) = service_with_memory();
    let mut input = sample_input("legacy-credential", "refresh-value", false);
    input.refresh_owner = RefreshOwner::CodexNative;
    let credential = service
        .provision_legacy_credential(input)
        .expect("provision");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let error = runtime
        .block_on(service.resolve_access_material(
            ManagedAuthProvider::Openai,
            Some(&credential.legacy_account_id),
        ))
        .expect_err("native owner");
    assert!(matches!(error, ManagedAuthCoreError::Conflict));
}

#[test]
fn resolver_rejects_grok_native_purpose_even_with_fyagent_owner() {
    let (service, _dir) = service_with_memory();
    let mut input = sample_input("xai-user-1", "refresh-proxy", false);
    input.provider = ManagedAuthProvider::Xai;
    input.purpose = CredentialPurpose::GrokNative;
    input.consumer = Some(ManagedAuthConsumer::Grokbuild);
    input.refresh_owner = RefreshOwner::Fyagent;
    let credential = service
        .provision_legacy_credential(input)
        .expect("provision");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let error = runtime
        .block_on(service.resolve_credential_access(credential))
        .expect_err("grok native");
    assert!(matches!(error, ManagedAuthCoreError::Conflict));
    let overview = service.overview();
    let xai = overview
        .providers
        .iter()
        .find(|provider| provider.provider == ManagedAuthProvider::Xai)
        .expect("xai");
    assert!(xai.available);
    assert_eq!(
        xai.consumers,
        vec![
            ManagedAuthConsumer::Opencode,
            ManagedAuthConsumer::FyagentProxy
        ]
    );
    assert_eq!(
        xai.login_methods,
        vec![crate::services::managed_auth::ManagedAuthLoginMethod::DeviceCode]
    );
    let grok = overview
        .connections
        .iter()
        .find(|connection| connection.consumer == ManagedAuthConsumer::Grokbuild)
        .expect("grok");
    assert_ne!(
        grok.auth_status,
        crate::services::managed_auth::ManagedAuthConnectionState::Connected
    );
    assert!(grok
        .reason_codes
        .contains(&ManagedAuthReasonCode::NativeProjectionUnavailable));
    assert_eq!(
        grok.allowed_actions,
        vec![super::super::ManagedAuthConnectionAction::Refresh]
    );
    assert_eq!(grok.official_session_preserved, None);
    assert_eq!(grok.request_mode, ManagedAuthRequestMode::Unknown);
    assert_eq!(grok.request_provider_label, None);
}

#[test]
fn proxy_and_grok_sessions_stay_separate_lineages() {
    let (service, _dir) = service_with_memory();
    let mut proxy = sample_input("xai-user-1", "refresh-proxy", true);
    proxy.provider = ManagedAuthProvider::Xai;
    let mut grok = sample_input("xai-user-1", "refresh-grok", false);
    grok.provider = ManagedAuthProvider::Xai;
    grok.purpose = CredentialPurpose::GrokNative;
    grok.consumer = Some(ManagedAuthConsumer::Grokbuild);
    let proxy_cred = service.provision_legacy_credential(proxy).expect("proxy");
    let grok_cred = service.provision_legacy_credential(grok).expect("grok");
    assert_ne!(proxy_cred.credential_id, grok_cred.credential_id);
    let proxy_bundle = service
        .readback_bundle(&proxy_cred.secret_handle)
        .expect("proxy bundle");
    let grok_bundle = service
        .readback_bundle(&grok_cred.secret_handle)
        .expect("grok bundle");
    assert_eq!(proxy_bundle.refresh_token(), Some("refresh-proxy"));
    assert_eq!(grok_bundle.refresh_token(), Some("refresh-grok"));
}

#[test]
fn unreadable_opencode_file_exposes_no_write_action_until_repaired() {
    let (service, _dir) = service_with_memory();
    let mut input = sample_input("opencode-auth-reuse", "fixture-refresh", false);
    input.purpose = CredentialPurpose::OpencodeProvider;
    input.consumer = Some(ManagedAuthConsumer::Opencode);
    service
        .provision_legacy_credential(input)
        .expect("fixture credential");
    let path = service.opencode_auth_path();
    std::fs::create_dir_all(path.parent().expect("parent")).expect("temp dir");
    std::fs::write(&path, b"{broken fixture}").expect("malformed fixture");
    let summary = service
        .overview()
        .connections
        .into_iter()
        .find(|row| {
            row.consumer == ManagedAuthConsumer::Opencode
                && row.provider == Some(ManagedAuthProvider::Openai)
        })
        .expect("slot");
    assert_eq!(
        summary.allowed_actions,
        vec![super::super::ManagedAuthConnectionAction::Refresh]
    );
    assert!(!service
        .overview()
        .providers
        .iter()
        .find(|row| row.provider == ManagedAuthProvider::Openai)
        .expect("provider")
        .consumers
        .contains(&ManagedAuthConsumer::Opencode));
    assert_eq!(
        std::fs::read(&path).expect("unchanged fixture"),
        b"{broken fixture}"
    );
    std::fs::write(&path, b"{}").expect("manual repair");
    let summary = service
        .overview()
        .connections
        .into_iter()
        .find(|row| {
            row.consumer == ManagedAuthConsumer::Opencode
                && row.provider == Some(ManagedAuthProvider::Openai)
        })
        .expect("repaired slot");
    assert!(summary
        .allowed_actions
        .contains(&super::super::ManagedAuthConnectionAction::ConnectAccount));
    assert!(service
        .overview()
        .providers
        .iter()
        .find(|row| row.provider == ManagedAuthProvider::Openai)
        .expect("provider")
        .consumers
        .contains(&ManagedAuthConsumer::Opencode));
    assert_eq!(std::fs::read(&path).expect("read-only observation"), b"{}");
}

#[test]
fn overview_has_no_secret_fields() {
    let (service, _dir) = service_with_memory();
    service
        .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", true))
        .expect("provision");
    let value = serde_json::to_value(service.overview()).expect("json");
    let text = value.to_string().to_ascii_lowercase();
    for forbidden in [
        "access_token",
        "refresh_token",
        "id_token",
        "authorization_code",
        "device_auth_id",
        "\"devicecode\"",
        "secretref",
        "secret_ref",
        "verifier",
        "refresh-value",
    ] {
        assert!(!text.contains(forbidden), "leaked {forbidden}");
    }
}

#[test]
fn unrouted_proxy_observation_clears_provider_label() {
    let record = ConnectionRecord {
        connection_id: "mc1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        consumer: ManagedAuthConsumer::FyagentProxy,
        target_id: String::new(),
        provider_slot: "openai".into(),
        credential_id: None,
        desired_revision: "mr1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            .into(),
        observed_revision: None,
        status: ConnectionStatus::Checking,
        request_mode: ManagedAuthRequestMode::Unknown,
        request_provider_label: Some("openai".into()),
        official_session_preserved: None,
        pending_restart: false,
        created_at: 1,
        updated_at: 1,
    };
    let mut summary = connection_summary(&record, &[]);
    assert_eq!(summary.request_provider_label.as_deref(), Some("openai"));
    apply_proxy_route_observation(&mut summary, Some(false));
    assert_eq!(
        summary.auth_status,
        ManagedAuthConnectionState::Disconnected
    );
    assert_eq!(summary.request_mode, ManagedAuthRequestMode::None);
    assert_eq!(summary.request_provider_label, None);
}

#[test]
fn overview_counts_named_proxy_slots_that_are_not_routing() {
    let (service, _dir) = service_with_memory();
    service
        .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", true))
        .expect("provision");
    let overview = service.overview();
    assert_eq!(overview.accounts.len(), 1);
    let proxy = overview
        .connections
        .iter()
        .find(|connection| connection.consumer == ManagedAuthConsumer::FyagentProxy)
        .expect("proxy");
    assert_eq!(
        proxy.account_id.as_deref(),
        Some(overview.accounts[0].account_id.as_str())
    );
    assert_ne!(proxy.auth_status, ManagedAuthConnectionState::Connected);
    assert_eq!(overview.accounts[0].connected_consumer_count, 1);
    for connection in &overview.connections {
        if connection.request_mode == ManagedAuthRequestMode::None {
            assert_eq!(connection.request_provider_label, None);
        }
    }
}

#[test]
fn migration_finalizes_after_readback_and_is_idempotent() {
    let (service, dir) = service_with_memory();
    let source = dir.path().join("codex_oauth_auth.json");
    std::fs::write(
        &source,
        r#"{
              "version": 2,
              "accounts": {
                "legacy-credential": {
                  "credential_id": "legacy-credential",
                  "chatgpt_account_id": "workspace-subject",
                  "email": "person@example.com",
                  "refresh_token": "refresh-value",
                  "authenticated_at": 1700000000
                }
              },
              "default_account_id": "legacy-credential"
            }"#,
    )
    .expect("write source");
    service.startup().expect("startup");
    let backup = dir.path().join("codex_oauth_auth.json.managed-auth-v1.bak");
    assert!(backup.exists(), "source should be renamed after readback");
    assert!(!source.exists());
    assert!(service.legacy_store_sealed(CODEX_MIGRATION_ID));
    service.startup().expect("second startup");
    assert!(backup.exists());
    let overview = service.overview();
    assert_eq!(overview.accounts.len(), 1);
    assert_eq!(overview.accounts[0].login, "person@example.com");
}

#[test]
fn migration_failure_leaves_source_file() {
    let (service, dir) = service_with_memory();
    let source = dir.path().join("copilot_auth.json");
    std::fs::write(
        &source,
        r#"{"version":1,"accounts":{},"github_token":"token"}"#,
    )
    .expect("write");
    let _ = service.startup();
    assert!(source.exists(), "blocked migration must not rename source");
    let fail = service.fail_closed_snapshot();
    assert!(fail.migration_blocked);
    assert!(!service.legacy_store_sealed(COPILOT_MIGRATION_ID));
}

#[test]
fn cas_serializes_refresh_and_rejects_stale_generation_race() {
    let (service, _dir) = service_with_memory();
    let credential = service
        .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", false))
        .expect("provision");
    let first = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
        credential_id: credential.credential_id.clone(),
        provider: credential.provider,
        generation: 2,
        access_token: Some("access-first".to_string()),
        refresh_token: Some("refresh-first".to_string()),
        id_token: None,
        token_type: None,
        granted_scopes: Vec::new(),
        issued_at: None,
        expires_at: None,
    })
    .expect("first");
    let second = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
        credential_id: credential.credential_id.clone(),
        provider: credential.provider,
        generation: 2,
        access_token: Some("access-second".to_string()),
        refresh_token: Some("refresh-second".to_string()),
        id_token: None,
        token_type: None,
        granted_scopes: Vec::new(),
        issued_at: None,
        expires_at: None,
    })
    .expect("second");
    std::thread::scope(|scope| {
        let left = scope.spawn(|| {
            service.replace_bundle_cas(&credential.credential_id, 1, RefreshOwner::Fyagent, first)
        });
        let right = scope.spawn(|| {
            service.replace_bundle_cas(&credential.credential_id, 1, RefreshOwner::Fyagent, second)
        });
        let left = left.join().expect("left").expect("cas");
        let right = right.join().expect("right").expect("cas");
        assert_ne!(left, right, "exactly one generation-1 CAS may commit");
    });
    let current = service
        .repository
        .get_credential(&credential.credential_id)
        .expect("read")
        .expect("present");
    assert_eq!(current.generation, 2);
    let bundle = service
        .readback_bundle(&current.secret_handle)
        .expect("readback");
    let refresh = bundle.refresh_token().expect("refresh");
    assert!(refresh == "refresh-first" || refresh == "refresh-second");
    assert_ne!(refresh, "refresh-value");
}

#[test]
fn completed_source_hash_mismatch_is_blocked_and_leaves_new_file() {
    let (service, dir) = service_with_memory();
    let source = dir.path().join("codex_oauth_auth.json");
    std::fs::write(
        &source,
        r#"{
              "version": 2,
              "accounts": {
                "legacy-credential": {
                  "credential_id": "legacy-credential",
                  "chatgpt_account_id": "workspace-subject",
                  "email": "person@example.com",
                  "refresh_token": "refresh-value",
                  "authenticated_at": 1700000000
                }
              },
              "default_account_id": "legacy-credential"
            }"#,
    )
    .expect("write source");
    service.startup().expect("startup");
    std::fs::write(
        &source,
        r#"{
              "version": 2,
              "accounts": {
                "other": {
                  "credential_id": "other",
                  "chatgpt_account_id": "other-subject",
                  "email": "other@example.com",
                  "refresh_token": "other-refresh",
                  "authenticated_at": 1700000001
                }
              }
            }"#,
    )
    .expect("write changed source");
    service.startup().expect("blocked startup still returns");
    assert!(source.exists(), "changed source must remain recoverable");
    let fail = service.fail_closed_snapshot();
    assert!(fail.migration_blocked);
    let overview = service.overview();
    assert!(overview
        .reason_codes
        .contains(&ManagedAuthReasonCode::MigrationBlocked));
}

#[test]
fn unavailable_secret_backend_does_not_rename_legacy_json() {
    let dir = tempdir().expect("tempdir");
    let source = dir.path().join("codex_oauth_auth.json");
    std::fs::write(
        &source,
        r#"{
              "version": 2,
              "accounts": {
                "legacy-credential": {
                  "credential_id": "legacy-credential",
                  "chatgpt_account_id": "workspace-subject",
                  "email": "person@example.com",
                  "refresh_token": "refresh-value",
                  "authenticated_at": 1700000000
                }
              }
            }"#,
    )
    .expect("write");
    let service = ManagedAuthService::new(
        Arc::new(Database::memory().expect("db")),
        SecretService::new(crate::services::secret::UnavailableSecretBackend::new()),
        dir.path().to_path_buf(),
    );
    service.startup().expect("fail closed");
    assert!(source.exists());
    let fail = service.fail_closed_snapshot();
    assert!(fail.secret_unavailable);
    assert!(!fail.migration_blocked);
    assert!(service.legacy_store_sealed(CODEX_MIGRATION_ID));
    assert!(service.overview().accounts.is_empty());
}

#[test]
fn mutation_operation_id_matches_frontend_uuid_contract() {
    let (service, _dir) = service_with_memory();
    let credential = service
        .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", true))
        .expect("provision");
    let row = service
        .repository
        .list_all_credentials()
        .expect("rows")
        .into_iter()
        .find(|row| row.credential.credential_id == credential.credential_id)
        .expect("row");
    let result = service
        .set_default_account(&row.identity.identity_id, &account_revision(&row))
        .expect("set default");
    let parsed = uuid::Uuid::parse_str(&result.operation_id).expect("uuid");
    assert_eq!(parsed.get_version_num(), 4);
    assert!(!result.operation_id.contains("mo1:"));
    let serialized = serde_json::to_value(&result).expect("json");
    assert!(serialized.get("secretRef").is_none());
    assert!(serialized.get("secret_ref").is_none());
}
