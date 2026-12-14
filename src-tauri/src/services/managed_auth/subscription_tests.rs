//! Isolated subscription integration: synthetic vault -> real Provider/Change
//! Plan -> real loopback Proxy -> fake vendor HTTP. No external login or file.

use super::migration::LegacyCredentialInput;
use super::*;
use crate::app_config::AppType;
use crate::database::Database;
use crate::services::change_plan::{ChangePlanService, WriterReceipt};
use crate::services::provider::{BindXaiManagedError, BindXaiManagedRequest, ProviderService};
use crate::services::secret::{MemorySecretBackend, SecretService};
use crate::store::AppState;

#[path = "subscription_opencode_tests.rs"]
mod opencode_tests;
#[path = "subscription_transport_tests.rs"]
mod transport_tests;
use serde_json::{json, Value};
use serial_test::serial;
use std::sync::Arc;

struct TestHome(Option<std::ffi::OsString>, Option<std::ffi::OsString>);
impl TestHome {
    fn set(path: &std::path::Path) -> Self {
        let previous = std::env::var_os("FYAGENT_TEST_HOME");
        let data_home = std::env::var_os("XDG_DATA_HOME");
        let guard = Self(previous, data_home);
        std::env::set_var("FYAGENT_TEST_HOME", path);
        assert_eq!(crate::config::get_home_dir(), path);
        std::env::set_var("XDG_DATA_HOME", path.join(".local/share"));
        crate::settings::reload_settings().unwrap();
        guard
    }
}
impl Drop for TestHome {
    fn drop(&mut self) {
        match self.1.take() {
            Some(value) => std::env::set_var("XDG_DATA_HOME", value),
            None => std::env::remove_var("XDG_DATA_HOME"),
        }
        match self.0.take() {
            Some(value) => std::env::set_var("FYAGENT_TEST_HOME", value),
            None => std::env::remove_var("FYAGENT_TEST_HOME"),
        }
        crate::settings::reload_settings().unwrap();
    }
}

fn seed(auth: &ManagedAuthService<MemorySecretBackend>, account: &str) -> CredentialRecord {
    seed_provider(auth, account, ManagedAuthProvider::Xai)
}

fn seed_provider(
    auth: &ManagedAuthService<MemorySecretBackend>,
    account: &str,
    provider: ManagedAuthProvider,
) -> CredentialRecord {
    let credential = auth
        .provision_legacy_credential(LegacyCredentialInput {
            migration_id: None,
            provider,
            purpose: CredentialPurpose::ProxyUpstream,
            consumer: Some(ManagedAuthConsumer::FyagentProxy),
            legacy_account_id: account.into(),
            provider_subject: account.into(),
            provider_tenant: if provider == ManagedAuthProvider::Openai {
                format!("member-v2:{}", "a".repeat(64))
            } else {
                String::new()
            },
            login: format!("{account}@example.test"),
            display_name: None,
            avatar_url: None,
            access_token: None,
            refresh_token: Some(zeroize::Zeroizing::new(format!(
                "synthetic-refresh-{account}"
            ))),
            id_token: None,
            access_expires_at: None,
            desired_status: CredentialStatus::Ready,
            refresh_owner: RefreshOwner::Fyagent,
            authenticated_at: 1_700_000_000,
            make_default: true,
        })
        .unwrap();
    let bundle = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
        credential_id: credential.credential_id.clone(),
        provider,
        generation: credential.generation + 1,
        access_token: Some(format!("synthetic-access-{account}")),
        refresh_token: Some(format!("synthetic-refresh-{account}")),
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
    auth.repository
        .get_credential(&credential.credential_id)
        .unwrap()
        .unwrap()
}

fn request(app: &str, identity: &str) -> BindXaiManagedRequest {
    BindXaiManagedRequest {
        consent_id: None,
        app: app.into(),
        account_id: identity.into(),
        model_id: "grok-build".into(),
    }
}

fn grant(state: &AppState, identity: &str, target: &str) -> String {
    crate::services::experimental_subscriptions::grant_for_test(&state.db, identity, target)
}

fn consented_request(app: &str, identity: &str, consent_id: &str) -> BindXaiManagedRequest {
    BindXaiManagedRequest {
        consent_id: Some(consent_id.into()),
        ..request(app, identity)
    }
}

fn fixture() -> (
    tempfile::TempDir,
    TestHome,
    Arc<AppState>,
    Arc<ManagedAuthService<MemorySecretBackend>>,
) {
    let home = tempfile::tempdir().unwrap();
    let guard = TestHome::set(home.path());
    let db = Arc::new(Database::memory().unwrap());
    db.create_change_plan_tables_for_tests().unwrap();
    let auth = Arc::new(ManagedAuthService::new(
        db.clone(),
        SecretService::new(MemorySecretBackend::new()),
        home.path().join("vault-meta"),
    ));
    let state = Arc::new(AppState::new(db));
    (home, guard, state, auth)
}

#[test]
#[serial]
fn subscription_vault_binding_rejects_missing_purpose_and_conflicting_provider() {
    let (_home, _guard, state, auth) = fixture();
    // Missing accounts cannot receive consent and are blocked by the policy gate before vault lookup.
    assert!(matches!(
        ProviderService::bind_xai_managed(&state, &auth, request("codex", "missing")),
        Err(BindXaiManagedError::ExperimentalSubscriptionPolicyBlocked)
    ));
    let credential = seed(&auth, "selected");
    let codex_consent = grant(&state, &credential.identity_id, "codex");
    let bound = ProviderService::bind_xai_managed(
        &state,
        &auth,
        consented_request("codex", &credential.identity_id, &codex_consent),
    )
    .unwrap();
    assert!(!bound.activated);
    let again = ProviderService::bind_xai_managed(
        &state,
        &auth,
        consented_request("codex", &credential.identity_id, &codex_consent),
    )
    .unwrap();
    assert!(again.already_bound);
    assert!(bound.snapshot_id.is_some());
    assert!(again.snapshot_id.is_none());
    let mut altered = state
        .db
        .get_provider_by_id(&bound.provider_id, "codex")
        .unwrap()
        .unwrap();
    altered.settings_config["config"] = json!("model = \"changed-model\"");
    state.db.save_provider("codex", &altered).unwrap();
    assert!(matches!(
        ProviderService::bind_xai_managed(
            &state,
            &auth,
            consented_request("codex", &credential.identity_id, &codex_consent)
        ),
        Err(BindXaiManagedError::ProviderConflict)
    ));
    assert_eq!(
        state
            .db
            .get_provider_by_id(&bound.provider_id, "codex")
            .unwrap()
            .unwrap()
            .settings_config,
        altered.settings_config
    );
    let preview = crate::services::change_snapshot::undo(
        bound.snapshot_id.as_deref().unwrap(),
        false,
        None,
        &crate::services::provider::snapshot::ProviderDomain(&state),
    )
    .unwrap();
    assert_eq!(preview.status, "conflict");
    let undo = crate::services::change_snapshot::undo(
        bound.snapshot_id.as_deref().unwrap(),
        true,
        Some(&preview.conflict_paths),
        &crate::services::provider::snapshot::ProviderDomain(&state),
    )
    .unwrap();
    assert_eq!(undo.status, "undone");
    assert!(state
        .db
        .get_provider_by_id(&bound.provider_id, "codex")
        .unwrap()
        .is_none());
    auth.repository
        .transfer_refresh_owner(
            &credential.credential_id,
            credential.generation,
            RefreshOwner::Fyagent,
            RefreshOwner::GrokNative,
            chrono::Utc::now().timestamp(),
        )
        .unwrap();
    // Native-owned credentials are ineligible for proxy consent and stop at the policy gate.
    assert!(matches!(
        ProviderService::bind_xai_managed(
            &state,
            &auth,
            request("claude", &credential.identity_id)
        ),
        Err(BindXaiManagedError::ExperimentalSubscriptionPolicyBlocked)
    ));
}

#[test]
#[serial]
fn subscription_account_names_are_distinct_and_saved_names_are_idempotent() {
    let (_home, _guard, state, auth) = fixture();
    let first = seed(&auth, "selected");
    let second = seed(&auth, "other");
    let first_consent = grant(&state, &first.identity_id, "codex");
    state.db.conn.lock().unwrap().execute(
        "UPDATE managed_auth_identities SET display_name = 'Shared label' WHERE provider = 'xai'", [],
    ).unwrap();
    let bound = ProviderService::bind_xai_managed(
        &state,
        &auth,
        consented_request("codex", &first.identity_id, &first_consent),
    )
    .unwrap();
    let second_consent = grant(&state, &second.identity_id, "codex");
    let other = ProviderService::bind_xai_managed(
        &state,
        &auth,
        consented_request("codex", &second.identity_id, &second_consent),
    )
    .unwrap();
    assert!(bound.provider_name.contains("Shared label"));
    assert!(other.provider_name.contains("Shared label"));
    assert_ne!(bound.provider_name, other.provider_name);
    assert_ne!(bound.provider_id, other.provider_id);
    let mut renamed = state
        .db
        .get_provider_by_id(&bound.provider_id, "codex")
        .unwrap()
        .unwrap();
    renamed.name = "My preferred Grok source".into();
    state.db.save_provider("codex", &renamed).unwrap();
    state.db.conn.lock().unwrap().execute(
        "UPDATE managed_auth_identities SET display_name = 'New public label' WHERE identity_id = ?1", [&first.identity_id],
    ).unwrap();
    assert!(matches!(
        ProviderService::bind_xai_managed(
            &state,
            &auth,
            consented_request("codex", &first.identity_id, &first_consent)
        ),
        Err(BindXaiManagedError::ExperimentalSubscriptionPolicyBlocked)
    ));
    let first_consent = grant(&state, &first.identity_id, "codex");
    let repeated = ProviderService::bind_xai_managed(
        &state,
        &auth,
        consented_request("codex", &first.identity_id, &first_consent),
    )
    .unwrap();
    assert!(repeated.already_bound);
    assert_eq!(repeated.provider_name, renamed.name);
    assert_eq!(repeated.provider_id, bound.provider_id);
    renamed
        .meta
        .as_mut()
        .unwrap()
        .auth_binding
        .as_mut()
        .unwrap()
        .account_id = Some(second.legacy_account_id);
    state.db.save_provider("codex", &renamed).unwrap();
    assert!(matches!(
        ProviderService::bind_xai_managed(
            &state,
            &auth,
            consented_request("codex", &first.identity_id, &first_consent)
        ),
        Err(BindXaiManagedError::ProviderConflict)
    ));
}

#[test]
#[serial]
fn subscription_concurrent_targets_do_not_stop_the_committed_listener() {
    check_concurrent_targets(true);
    check_concurrent_targets(false);
}

fn check_concurrent_targets(use_change_plan: bool) {
    use std::sync::mpsc;
    use std::time::Duration;

    let (_home, _guard, state, auth) = fixture();
    let credential = seed(&auth, "selected");
    let codex_consent = grant(&state, &credential.identity_id, "codex");
    let claude_consent = grant(&state, &credential.identity_id, "claude");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let mut global = runtime
        .block_on(state.db.get_global_proxy_config())
        .unwrap();
    global.listen_address = "127.0.0.1".into();
    global.listen_port = 0;
    global.proxy_enabled = false;
    runtime
        .block_on(state.db.update_global_proxy_config(global))
        .unwrap();
    // This case deliberately restarts the listener after A's compensation.
    // A Change Plan must keep its confirmed endpoint across that restart.
    // Allocate it through the actual ProxyService, not a throwaway port probe.
    let port = runtime.block_on(state.proxy_service.start()).unwrap().port;
    runtime.block_on(state.proxy_service.stop()).unwrap();
    let mut global = runtime
        .block_on(state.db.get_global_proxy_config())
        .unwrap();
    global.listen_port = port;
    runtime
        .block_on(state.db.update_global_proxy_config(global))
        .unwrap();
    let claude_path = crate::config::get_claude_settings_path();
    crate::config::write_json_file(&claude_path, &json!({"env":{"CUSTOM":"preserved"}})).unwrap();
    let claude_before = std::fs::read(&claude_path).unwrap();
    let codex_path = crate::codex_config::get_codex_config_path();
    std::fs::create_dir_all(codex_path.parent().unwrap()).unwrap();
    std::fs::write(&codex_path, "model = \"original\"\n").unwrap();
    let codex = ProviderService::bind_xai_managed(
        &state,
        &auth,
        consented_request("codex", &credential.identity_id, &codex_consent),
    )
    .unwrap();
    let plan = ChangePlanService::plan_codex_switch(&state, &codex.provider_id).unwrap();
    if !use_change_plan {
        state
            .db
            .set_current_provider("codex", &codex.provider_id)
            .unwrap();
        crate::settings::set_current_provider(&AppType::Codex, Some(&codex.provider_id)).unwrap();
    }

    // Freeze A after it starts the shared socket and fail that preparation.
    // B enters through Change Plan or the manual takeover while A is pending.
    let (events_tx, events_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = std::sync::Mutex::new(release_rx);
    state
        .proxy_service
        .set_managed_activation_test_hook(Some(Arc::new(move |app, phase| {
            events_tx.send((app.to_owned(), phase.to_owned())).unwrap();
            if app == "claude" && phase == "started" {
                release_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
                return Err("synthetic preparation failure".into());
            }
            Ok(())
        })));
    std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            let _entered = runtime.enter();
            ProviderService::bind_xai_managed(
                &state,
                &auth,
                consented_request("claude", &credential.identity_id, &claude_consent),
            )
        });
        assert_eq!(
            events_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            ("claude".into(), "waiting".into())
        );
        assert_eq!(
            events_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            ("claude".into(), "started".into())
        );
        let second = scope.spawn(|| {
            let _entered = runtime.enter();
            if !use_change_plan {
                assert!(ProviderService::resume_managed_proxy(&state, AppType::Codex).unwrap());
                return None;
            }
            Some(
                ChangePlanService::apply_codex_switch_at_with_writer(
                    &state,
                    &plan.plan_id,
                    &plan.plan_digest,
                    chrono::Utc::now().timestamp(),
                    |id| {
                        ProviderService::with_live_config_result(AppType::Codex, || {
                            ProviderService::switch_with_lock_held(&state, AppType::Codex, id)
                        })
                        .map(|result| WriterReceipt {
                            live_config_changed: result.live_config_changed,
                        })
                    },
                )
                .unwrap(),
            )
        });
        // Change Plan waits on the outer snapshot transaction. A manual
        // takeover still reaches the shared activation lock and waits there.
        if !use_change_plan {
            assert_eq!(
                events_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
                ("codex".into(), "waiting".into())
            );
        }
        assert!(
            matches!(
                events_rx.recv_timeout(Duration::from_millis(150)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ),
            "B must not adopt the listener before A completes compensation"
        );
        release_tx.send(()).unwrap();
        assert!(matches!(
            first.join().unwrap(),
            Err(BindXaiManagedError::ApplyFailedRolledBack)
        ));
        if let Some(outcome) = second.join().unwrap() {
            assert!(
                matches!(
                    serde_json::to_value(&outcome).unwrap()["job"]["resultCode"].as_str(),
                    Some("applied" | "applied_restart_recommended" | "applied_with_warning")
                ),
                "unexpected Change Plan result: {:?}",
                serde_json::to_value(&outcome).unwrap()
            );
        }
    });
    state.proxy_service.set_managed_activation_test_hook(None);
    assert_eq!(std::fs::read(&claude_path).unwrap(), claude_before);
    assert!(state.db.get_all_providers("claude").unwrap().is_empty());
    assert!(
        !runtime
            .block_on(state.db.get_proxy_config_for_app("claude"))
            .unwrap()
            .enabled
    );
    assert!(
        runtime
            .block_on(state.db.get_proxy_config_for_app("codex"))
            .unwrap()
            .enabled
    );
    assert_eq!(
        state.db.get_current_provider("codex").unwrap().as_deref(),
        Some(codex.provider_id.as_str())
    );
    assert!(runtime.block_on(state.proxy_service.is_running()));
    let port = runtime
        .block_on(state.proxy_service.get_status())
        .unwrap()
        .port;
    assert_ne!(port, 0);
    assert!(std::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).is_ok());
    assert!(std::fs::read_to_string(codex_path)
        .unwrap()
        .contains(&format!("127.0.0.1:{port}")));
    runtime
        .block_on(state.proxy_service.stop_with_restore())
        .unwrap();
}

#[test]
#[serial]
fn subscription_port_conflict_restores_current_files_flags_and_provider_rows() {
    let (_home, _guard, state, auth) = fixture();
    let credential = seed(&auth, "selected");
    let claude_consent = grant(&state, &credential.identity_id, "claude");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut global = runtime
        .block_on(state.db.get_global_proxy_config())
        .unwrap();
    global.listen_address = "127.0.0.1".into();
    global.listen_port = occupied.local_addr().unwrap().port();
    global.proxy_enabled = false;
    runtime
        .block_on(state.db.update_global_proxy_config(global.clone()))
        .unwrap();
    let mut app = runtime
        .block_on(state.db.get_proxy_config_for_app("claude"))
        .unwrap();
    app.enabled = false;
    app.auto_failover_enabled = true;
    runtime
        .block_on(state.db.update_proxy_config_for_app(app.clone()))
        .unwrap();
    let original = crate::provider::Provider::with_id(
        "original-source".into(),
        "Original".into(),
        json!({"env":{"ANTHROPIC_BASE_URL":"https://original.example", "ANTHROPIC_API_KEY":"synthetic-api-key"}}),
        None,
    );
    state.db.save_provider("claude", &original).unwrap();
    state
        .db
        .set_current_provider("claude", &original.id)
        .unwrap();
    crate::settings::set_current_provider(&AppType::Claude, Some(&original.id)).unwrap();
    let settings = crate::config::get_claude_settings_path();
    crate::config::write_json_file(
        &settings,
        &json!({"permissions":{"deny":["Bash(rm:*)"]},"env":{"CUSTOM":"preserve"}}),
    )
    .unwrap();
    let before = std::fs::read(&settings).unwrap();
    assert!(matches!(
        ProviderService::bind_xai_managed(
            &state,
            &auth,
            consented_request("claude", &credential.identity_id, &claude_consent)
        ),
        Err(BindXaiManagedError::ApplyFailedRolledBack)
    ));
    assert_eq!(std::fs::read(&settings).unwrap(), before);
    assert_eq!(state.db.get_all_providers("claude").unwrap().len(), 1);
    assert_eq!(
        state.db.get_current_provider("claude").unwrap().as_deref(),
        Some("original-source")
    );
    assert_eq!(
        crate::settings::get_current_provider(&AppType::Claude).as_deref(),
        Some("original-source")
    );
    assert!(runtime
        .block_on(state.db.get_live_backup("claude"))
        .unwrap()
        .is_none());
    assert!(!runtime.block_on(state.proxy_service.is_running()));
    assert_eq!(
        serde_json::to_value(
            runtime
                .block_on(state.db.get_proxy_config_for_app("claude"))
                .unwrap()
        )
        .unwrap(),
        serde_json::to_value(app).unwrap()
    );
    assert_eq!(
        serde_json::to_value(
            runtime
                .block_on(state.db.get_global_proxy_config())
                .unwrap()
        )
        .unwrap(),
        serde_json::to_value(global).unwrap()
    );
}

#[test]
#[serial]
fn subscription_runtime_rollback_tampering_reports_unknown() {
    for trigger in [
        "CREATE TRIGGER tamper_runtime AFTER UPDATE ON proxy_config WHEN NEW.app_type = 'claude' BEGIN UPDATE proxy_config SET max_retries = NEW.max_retries + 1 WHERE app_type = 'claude'; END;",
        "CREATE TRIGGER tamper_runtime AFTER UPDATE OF proxy_enabled ON proxy_config WHEN NEW.app_type = 'claude' AND NEW.proxy_enabled = 0 BEGIN UPDATE proxy_config SET enable_logging = 0 WHERE app_type = 'claude'; END;",
    ] {
        let (_home, _guard, state, auth) = fixture();
        let credential = seed(&auth, "selected");
        let claude_consent = grant(&state, &credential.identity_id, "claude");
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut global = runtime.block_on(state.db.get_global_proxy_config()).unwrap();
        global.listen_address = "127.0.0.1".into();
        global.listen_port = occupied.local_addr().unwrap().port();
        global.proxy_enabled = false;
        global.enable_logging = true;
        runtime.block_on(state.db.update_global_proxy_config(global)).unwrap();
        state.db.conn.lock().unwrap().execute_batch(trigger).unwrap();
        assert!(matches!(ProviderService::bind_xai_managed(&state, &auth, consented_request("claude", &credential.identity_id, &claude_consent)), Err(BindXaiManagedError::RollbackPartialStateUnknown)));
        assert!(!runtime.block_on(state.proxy_service.is_running()));
        assert!(state.db.get_all_providers("claude").unwrap().is_empty());
    }
}

#[test]
#[serial]
fn subscription_vault_to_both_cli_protocols_and_restore() {
    verify_subscription_cli_roundtrip(ManagedAuthProvider::Xai);
}

#[test]
#[serial]
fn subscription_openai_vault_to_cli_protocols_and_restore() {
    verify_subscription_cli_roundtrip(ManagedAuthProvider::Openai);
}

fn verify_subscription_cli_roundtrip(upstream_provider: ManagedAuthProvider) {
    let (home, _guard, state, auth) = fixture();
    let selected = seed_provider(&auth, "selected", upstream_provider);
    let _other_default = seed_provider(&auth, "other-default", upstream_provider);
    let claude_consent = grant(&state, &selected.identity_id, "claude");
    let codex_consent = grant(&state, &selected.identity_id, "codex");
    let grok_consent = grant(&state, &selected.identity_id, "grokbuild");
    let selected_model = if upstream_provider == ManagedAuthProvider::Xai {
        "grok-build"
    } else {
        "codex-fixture-model"
    };
    let bind_request = |app, consent_id| {
        let mut value = consented_request(app, &selected.identity_id, consent_id);
        value.model_id = selected_model.into();
        value
    };
    assert!(!home.path().join("vault-meta/xai_oauth_auth.json").exists());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let mut global = runtime
        .block_on(state.db.get_global_proxy_config())
        .unwrap();
    global.listen_address = "127.0.0.1".into();
    global.listen_port = 0;
    runtime
        .block_on(state.db.update_global_proxy_config(global))
        .unwrap();
    let claude_path = crate::config::get_claude_settings_path();
    crate::config::write_json_file(
        &claude_path,
        &json!({"permissions":{"deny":["Bash(rm:*)"]},"env":{"CUSTOM":"kept"}}),
    )
    .unwrap();
    let claude_before: Value = crate::config::read_json_file(&claude_path).unwrap();
    let config_path = crate::codex_config::get_codex_config_path();
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    let config_before = "model = \"original\"\n[features]\nweb_search_request = false\n[mcp_servers.fixture]\ncommand = \"fixture-command\"\n";
    std::fs::write(&config_path, config_before).unwrap();
    let auth_path = crate::codex_config::get_codex_auth_path();
    std::fs::write(
        &auth_path,
        b"{\"auth_mode\":\"chatgpt\",\"fixture\":\"preserved-native-login\"}",
    )
    .unwrap();
    let auth_before = std::fs::read(&auth_path).unwrap();
    let grok_path = crate::grok_config::get_grok_config_path();
    std::fs::create_dir_all(grok_path.parent().unwrap()).unwrap();
    let grok_before = "# preserved user settings\n[models]\ndefault = \"original\"\n[model.original]\nmodel = \"original\"\nbase_url = \"https://fixture.example/v1\"\napi_key = \"synthetic-user-key\"\napi_backend = \"responses\"\ncontext_window = 32000\n[mcp_servers.fixture]\ncommand = \"grok-fixture-command\"\n";
    std::fs::write(&grok_path, grok_before).unwrap();
    let grok_auth_path = crate::grok_config::get_grok_config_dir().join("auth.json");
    let grok_auth_before = b"{\"fixture\":\"preserved-grok-native-login\"}";
    std::fs::write(&grok_auth_path, grok_auth_before).unwrap();
    let claude =
        ProviderService::bind_managed_proxy(&state, &auth, bind_request("claude", &claude_consent))
            .unwrap();
    assert!(claude.activated);
    let port = runtime
        .block_on(state.proxy_service.get_status())
        .unwrap()
        .port;
    assert_ne!(port, 0);
    let codex =
        ProviderService::bind_managed_proxy(&state, &auth, bind_request("codex", &codex_consent))
            .unwrap();
    assert!(!codex.activated);
    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        config_before
    );
    let saved = state
        .db
        .get_provider_by_id(&codex.provider_id, "codex")
        .unwrap()
        .unwrap();
    assert!(ProviderService::managed_proxy_account_is_ready(
        &state, &saved
    ));
    assert!(
        ProviderService::managed_proxy_codex_shape_is_valid(&saved),
        "shape: {}",
        saved.settings_config
    );
    let environment = crate::services::provider::inspect_codex_switch_environment(&state).unwrap();
    crate::services::provider::build_codex_switch_target_live_projection(
        &state,
        &saved,
        None,
        crate::services::provider::CodexSwitchIntent::Provider,
        &environment,
    )
    .unwrap();
    let plan = ChangePlanService::plan_codex_switch(&state, &codex.provider_id).unwrap();
    let outcome = ChangePlanService::apply_codex_switch_at_with_writer(
        &state,
        &plan.plan_id,
        &plan.plan_digest,
        chrono::Utc::now().timestamp(),
        |id| {
            ProviderService::with_live_config_result(AppType::Codex, || {
                ProviderService::switch_with_lock_held(&state, AppType::Codex, id)
            })
            .map(|result| WriterReceipt {
                live_config_changed: result.live_config_changed,
            })
        },
    )
    .unwrap();
    assert!(
        matches!(
            serde_json::to_value(&outcome).unwrap()["job"]["resultCode"].as_str(),
            Some("applied" | "applied_restart_recommended" | "applied_with_warning")
        ),
        "outcome: {:?}",
        serde_json::to_value(&outcome).unwrap()
    );
    assert_eq!(std::fs::read(&auth_path).unwrap(), auth_before);
    let codex_live = std::fs::read_to_string(&config_path).unwrap();
    assert!(codex_live.contains(&format!("127.0.0.1:{port}")));
    assert!(codex_live.contains("fixture-command"));
    let claude_live: Value = crate::config::read_json_file(&claude_path).unwrap();
    assert_eq!(claude_live["permissions"], claude_before["permissions"]);
    assert_eq!(claude_live["env"]["CUSTOM"], "kept");
    let grok = ProviderService::bind_managed_proxy(
        &state,
        &auth,
        bind_request("grokbuild", &grok_consent),
    )
    .unwrap();
    assert!(grok.activated);
    let grok_live = std::fs::read_to_string(&grok_path).unwrap();
    assert!(grok_live.contains(&format!("127.0.0.1:{port}/grokbuild/v1")));
    assert!(grok_live.contains("grok-fixture-command"));
    assert_eq!(std::fs::read(&grok_auth_path).unwrap(), grok_auth_before);
    let auth_kind = if upstream_provider == ManagedAuthProvider::Xai {
        "xai_oauth"
    } else {
        "codex_oauth"
    };
    assert_eq!(
        state
            .proxy_service
            .observe_managed_account_route(auth_kind, "selected", false),
        Some(true)
    );
    assert_eq!(
        state
            .proxy_service
            .observe_managed_account_route(auth_kind, "other-default", true),
        Some(false)
    );
    let captured = Arc::new(tokio::sync::Mutex::new(
        Vec::<(axum::http::HeaderMap, Value)>::new(),
    ));
    let capture = captured.clone();
    let (upstream, upstream_task) = runtime.block_on(async move {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = if upstream_provider == ManagedAuthProvider::Xai {
            "/v1/responses"
        } else {
            "/backend-api/codex/responses"
        };
        let router = axum::Router::new().route(
            endpoint,
            axum::routing::post(
                move |headers: axum::http::HeaderMap, axum::Json(body): axum::Json<Value>| {
                    let capture = capture.clone();
                    async move {
                        use axum::response::IntoResponse;
                        let streaming = body["stream"] == true;
                        capture.lock().await.push((headers, body));
                        let (response, events) = synthetic_responses(selected_model);
                        if streaming {
                            (
                                [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                                events,
                            )
                                .into_response()
                        } else {
                            axum::Json(response).into_response()
                        }
                    }
                },
            ),
        );
        let task = tokio::spawn(async move {
            axum::serve(server, router).await.unwrap();
        });
        (format!("http://{address}"), task)
    });
    for id in [&claude.provider_id, &codex.provider_id, &grok.provider_id] {
        crate::proxy::set_xai_integration_fixture(
            id,
            Some(crate::proxy::XaiIntegrationFixture {
                auth: auth.clone(),
                upstream: upstream.clone(),
            }),
        );
    }
    runtime.block_on(async {
        let client = reqwest::Client::new();
        let messages = client.post(format!("http://127.0.0.1:{port}/v1/messages"))
            .header("x-api-key", "PROXY_MANAGED").header("anthropic-version", "2023-06-01")
            .json(&json!({"model":"claude-sonnet-4-6","max_tokens":100,"messages":[{"role":"user","content":"hello"}],"stream":false}))
            .send().await.unwrap();
        let status = messages.status(); let body = messages.text().await.unwrap();
        assert!(status.is_success(), "Claude request: {status} {body}");
        assert!(body.contains("fixture-ok"));
        let responses = client.post(format!("http://127.0.0.1:{port}/v1/responses"))
            .bearer_auth("PROXY_MANAGED")
            .json(&json!({"model":"grok-build","input":[{"role":"user","content":"hello"}],"stream":false}))
            .send().await.unwrap();
        let status = responses.status(); let body = responses.text().await.unwrap();
        assert!(status.is_success(), "Codex request: {status} {body}");
        assert!(body.contains("fixture-ok"));
        let messages_stream = client.post(format!("http://127.0.0.1:{port}/v1/messages"))
            .header("x-api-key", "PROXY_MANAGED").header("anthropic-version", "2023-06-01")
            .header("x-xai-token-auth", "client-spoof").header("x-grok-model-override", "wrong-route")
            .json(&json!({"model":"claude-sonnet-4-6","max_tokens":100,"messages":[{"role":"user","content":"hello"}],"stream":true,"tools":[{"name":"get_weather","input_schema":{"type":"object","properties":{"city":{"type":"string"}}}}]}))
            .send().await.unwrap();
        assert!(messages_stream.status().is_success());
        let body = messages_stream.text().await.unwrap();
        for expected in ["event: message_start", "event: content_block_start", "get_weather", "input_json_delta", "Tokyo", "tool_use", "event: message_stop"] {
            assert!(body.contains(expected), "Missing Claude stream event {expected}: {body}");
        }
        let responses_stream = client.post(format!("http://127.0.0.1:{port}/v1/responses"))
            .bearer_auth("PROXY_MANAGED")
            .header("x-xai-token-auth", "client-spoof").header("x-grok-model-override", "wrong-route")
            .json(&json!({"model":"untrusted-client-model","input":[{"role":"user","content":"hello"}],"stream":true,"tools":[{"type":"function","name":"get_weather","parameters":{"type":"object","properties":{"city":{"type":"string"}}}}]}))
            .send().await.unwrap();
        assert!(responses_stream.status().is_success());
        let body = responses_stream.text().await.unwrap();
        for expected in ["event: response.created", "event: response.function_call_arguments.delta", "event: response.function_call_arguments.done", "get_weather", "call_fixture", "Tokyo", "event: response.completed"] {
            assert!(body.contains(expected), "Missing Codex stream event {expected}: {body}");
        }
        for streaming in [false, true] {
            let response = client.post(format!("http://127.0.0.1:{port}/grokbuild/v1/responses"))
                .bearer_auth("PROXY_MANAGED")
                .json(&json!({"model":"client-profile","input":[{"type":"function_call","call_id":"call_fixture","name":"get_weather","arguments":"{\"city\":\"Tokyo\"}"},{"type":"function_call_output","call_id":"call_fixture","output":""}],"stream":streaming}))
                .send().await.unwrap();
            let status = response.status();
            let body = response.text().await.unwrap();
            assert!(status.is_success(), "Grok Build {status}: {body}");
            assert!(body.contains("fixture-ok"));
            if streaming { assert!(body.contains("event: response.completed")); }
        }
        let requests = captured.lock().await;
        assert_eq!(requests.len(), 6);
        for (_, body) in requests.iter().skip(4) {
            assert!(body["input"].as_array().unwrap().iter().any(|item| item["type"] == "function_call_output" && item["call_id"] == "call_fixture" && item["output"] == ""));
        }
        for (headers, body) in requests.iter() {
            assert_eq!(headers["authorization"], "Bearer synthetic-access-selected");
            if upstream_provider == ManagedAuthProvider::Xai {
                assert_eq!(headers["x-xai-token-auth"], "xai-grok-cli");
                assert_eq!(headers["x-grok-model-override"], selected_model);
                assert!(body.get("reasoning").is_none());
            } else {
                assert_eq!(headers["chatgpt-account-id"], "selected");
                assert_eq!(headers["originator"], "codex_cli_rs");
                assert!(headers.contains_key("version"));
                assert_eq!(body["store"], false);
                assert!(body.get("max_output_tokens").is_none());
                assert!(body["include"].as_array().unwrap().iter().any(|value| value == "reasoning.encrypted_content"));
            }
            assert_eq!(body["model"], selected_model);
            assert!(body.get("messages").is_none());
            assert!(body.get("input").is_some());
        }
    });
    let public = serde_json::to_string(&plan).unwrap()
        + &serde_json::to_string(&outcome).unwrap()
        + &serde_json::to_string(&claude).unwrap()
        + &serde_json::to_string(&codex).unwrap()
        + &codex_live
        + &grok_live
        + &serde_json::to_string(&claude_live).unwrap();
    assert!(!public.contains("synthetic-access"));
    assert!(!public.contains("synthetic-refresh"));
    let mut next_request = consented_request("codex", &selected.identity_id, &codex_consent);
    next_request.model_id = "grok-next".into();
    let next = ProviderService::bind_managed_proxy(&state, &auth, next_request).unwrap();
    let next_plan = ChangePlanService::plan_codex_switch(&state, &next.provider_id).unwrap();
    auth.repository
        .set_status(
            &selected.credential_id,
            CredentialStatus::RequiresReauth,
            chrono::Utc::now().timestamp(),
        )
        .unwrap();
    let rejected = ChangePlanService::apply_codex_switch_at_with_writer(
        &state,
        &next_plan.plan_id,
        &next_plan.plan_digest,
        chrono::Utc::now().timestamp(),
        |_| -> Result<WriterReceipt, ()> { panic!("revoked account must not reach the writer") },
    )
    .unwrap();
    assert_eq!(
        rejected.error_code,
        Some(crate::services::change_plan::ChangePlanErrorCode::ManagedBindingUnavailable)
    );
    assert_eq!(
        state.db.get_current_provider("codex").unwrap().as_deref(),
        Some(codex.provider_id.as_str())
    );
    runtime.block_on(async {
        let response = reqwest::Client::new()
            .post(format!("http://127.0.0.1:{port}/v1/responses"))
            .timeout(std::time::Duration::from_secs(5))
            .bearer_auth("PROXY_MANAGED")
            .json(&json!({"model":"grok-build","input":"revoked","stream":false}))
            .send()
            .await
            .unwrap();
        assert!(!response.status().is_success());
        assert_eq!(
            captured.lock().await.len(),
            6,
            "revocation must not fall back or call upstream"
        );
    });
    // Native Codex login can rotate independently during proxy use. Restore
    // must retain the new file instead of replaying the old login backup.
    let rotated_auth = b"{\"auth_mode\":\"chatgpt\",\"fixture\":\"new-native-login\"}";
    std::fs::write(&auth_path, rotated_auth).unwrap();
    runtime
        .block_on(state.proxy_service.stop_with_restore())
        .unwrap();
    assert_eq!(
        crate::config::read_json_file::<Value>(&claude_path).unwrap(),
        claude_before
    );
    assert_eq!(std::fs::read(&auth_path).unwrap(), rotated_auth);
    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        config_before
    );
    assert_eq!(std::fs::read_to_string(&grok_path).unwrap(), grok_before);
    assert_eq!(std::fs::read(&grok_auth_path).unwrap(), grok_auth_before);
    assert_eq!(
        state
            .proxy_service
            .observe_managed_account_route(auth_kind, "selected", false),
        Some(false)
    );
    for id in [&claude.provider_id, &codex.provider_id, &grok.provider_id] {
        crate::proxy::set_xai_integration_fixture(id, None);
    }
    upstream_task.abort();
}

fn synthetic_responses(model: &str) -> (Value, String) {
    use crate::proxy::providers::codex_responses_sse as sse;
    let message = sse::message_item("msg_fixture", "fixture-ok");
    let tool = json!({"id":"fc_fixture","type":"function_call","status":"completed","call_id":"call_fixture","name":"get_weather","arguments":"{\"city\":\"Tokyo\"}"});
    let response = json!({"id":"resp_fixture","object":"response","created_at":123,"status":"completed","model":model,"output":[message, tool],"usage":{"input_tokens":2,"output_tokens":3,"total_tokens":5,"input_tokens_details":{"cached_tokens":1}}});
    let created = json!({"id":"resp_fixture","object":"response","status":"in_progress","model":model,"output":[]});
    let mut events = vec![
        sse::response_created(&created),
        sse::message_item_added(0, "msg_fixture"),
        sse::message_content_part_added(0, "msg_fixture"),
        sse::output_text_delta(0, "msg_fixture", "fixture-ok"),
    ];
    events.extend(sse::message_close(0, "msg_fixture", "fixture-ok").0);
    let mut pending_tool = tool.clone();
    pending_tool["arguments"] = json!("");
    pending_tool["status"] = json!("in_progress");
    events.push(sse::output_item_added(1, &pending_tool));
    events.push(sse::function_call_arguments_delta(
        1,
        "fc_fixture",
        "{\"city\":",
    ));
    events.push(sse::function_call_arguments_delta(
        1,
        "fc_fixture",
        "\"Tokyo\"}",
    ));
    events.push(sse::function_call_arguments_done(
        1,
        "fc_fixture",
        "{\"city\":\"Tokyo\"}",
    ));
    events.push(sse::output_item_done(1, &tool));
    events.push(sse::response_completed(&response));
    let text = events
        .iter()
        .map(|bytes| std::str::from_utf8(bytes).unwrap())
        .collect::<String>();
    (response, text)
}
