//! No settings opt-in, policy approval or consent is installed in these fixtures.
//! Use the public service boundaries so a renderer-only check cannot satisfy them.
use super::*;
use crate::provider::{AuthBinding, AuthBindingSource, Provider, ProviderMeta};
use crate::services::workbuddy::{self, subscription};
use std::fs;

const BLOCKED: &str = "experimental_subscription_policy_blocked";

fn counted_auth(
    state: &AppState,
    home: &tempfile::TempDir,
) -> (MemorySecretBackend, ManagedAuthService<MemorySecretBackend>) {
    let memory = MemorySecretBackend::new();
    let auth = ManagedAuthService::new(
        state.db.clone(),
        SecretService::new(memory.clone()),
        home.path().join("vault-meta"),
    );
    (memory, auth)
}

#[test]
#[serial]
fn gate507_suggestions_do_not_open_an_account_before_consent() {
    let (home, _guard, state, _) = fixture();
    let (memory, auth) = counted_auth(&state, &home);
    let first = seed(&auth, "first");
    let other = seed(&auth, "other");
    let reads = memory.operation_count();
    let results = [first, other].map(|credential| {
        futures::executor::block_on(auth.fetch_xai_models(&credential.identity_id, None))
            .map(|models| models.len())
    });
    assert_eq!(
        (memory.operation_count() - reads, results),
        (0, [Err(BLOCKED.into()), Err(BLOCKED.into())])
    );
}

#[test]
#[serial]
fn gate507_unregistered_target_stops_before_account_lookup() {
    let (_home, _guard, state, auth) = fixture();
    let missing = format!("ma1:{}", "a".repeat(32));
    let errors = ["gemini", "opencode", "workbuddy"].map(|target| {
        ProviderService::bind_managed_proxy(&state, &auth, request(target, &missing))
            .err()
            .map(|e| e.to_string())
    });
    assert_eq!(errors, std::array::from_fn(|_| Some(BLOCKED.into())));
}

#[test]
#[serial]
fn gate507_codex_and_compatibility_bindings_cannot_even_save_drafts() {
    let (home, _guard, state, _) = fixture();
    let (memory, auth) = counted_auth(&state, &home);
    let xai = seed(&auth, "selected");
    let openai = seed_provider(&auth, "second", ManagedAuthProvider::Openai);
    let reads = memory.operation_count();
    let results = [
        ProviderService::bind_managed_proxy(&state, &auth, request("codex", &openai.identity_id)),
        ProviderService::bind_xai_managed(&state, &auth, request("codex", &xai.identity_id)),
        ProviderService::bind_xai_managed(
            &state,
            &auth,
            request("claude-desktop", &xai.identity_id),
        ),
    ]
    .map(|result| result.err().map(|error| error.to_string()));
    let stored =
        ["codex", "claude-desktop"].map(|app| state.db.get_all_providers(app).unwrap().len());
    assert_eq!(
        (memory.operation_count() - reads, stored, results),
        (0, [0, 0], std::array::from_fn(|_| Some(BLOCKED.into())))
    );
}

#[test]
#[serial]
fn gate507_opencode_revision_does_not_authorize_activation() {
    let (_home, _guard, state, auth) = fixture();
    let selected = seed_provider(&auth, "selected", ManagedAuthProvider::Openai);
    let (path, original, native, bytes) = write_native();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _entered = rt.enter();
    ephemeral(&rt, &state);
    let result = ProviderService::bind_opencode_managed_proxy(
        &state,
        &auth,
        bind_request(&selected.identity_id, "test-model"),
    );
    let listening = rt.block_on(state.proxy_service.is_running());
    if listening {
        rt.block_on(state.proxy_service.stop()).unwrap();
    }
    assert_eq!(fs::read(native).unwrap(), bytes);
    let saved = state.db.get_all_providers("opencode").unwrap().len();
    let changed = fs::read(&path).unwrap() != original;
    let backup = path.with_file_name("opencode.json.backup").exists();
    assert_eq!(
        (
            listening,
            changed,
            backup,
            saved,
            result.err().map(|e| e.to_string())
        ),
        (false, false, false, 0, Some(BLOCKED.into()))
    );
}

// Import the shape saved before the gate existed. Do not use the new binding
// command to bootstrap startup tests since the command must reject by default.
fn legacy_xai(app: &str, settings: Value) -> Provider {
    let mut provider = Provider::with_id(
        format!("fyagent-xai-{app}-36f9183012e56a72390a0dd4"),
        "Subscription fixture".into(),
        settings,
        Some("https://x.ai/grok".into()),
    );
    provider.meta = Some(ProviderMeta {
        provider_type: Some("xai_oauth".into()),
        auth_binding: Some(AuthBinding {
            source: AuthBindingSource::ManagedAccount,
            auth_provider: Some("xai_oauth".into()),
            account_id: Some("selected".into()),
        }),
        ..Default::default()
    });
    provider
}

fn legacy_opencode(state: &AppState, rt: &tokio::runtime::Runtime) -> Provider {
    let provider = legacy_xai(
        "opencode",
        json!({
            "npm":"@ai-sdk/openai","name":"Grok subscription",
            "options":{"baseURL":crate::proxy::providers::XAI_SUBSCRIPTION_BASE_URL,"apiKey":"PROXY_MANAGED"},
            "models":{"grok-build":{"name":"grok-build"}}
        }),
    );
    state.db.save_provider("opencode", &provider).unwrap();
    state
        .db
        .set_current_provider("opencode", &provider.id)
        .unwrap();
    crate::settings::set_current_provider(&AppType::OpenCode, Some(&provider.id)).unwrap();
    let mut config = rt
        .block_on(state.db.get_proxy_config_for_app("opencode"))
        .unwrap();
    config.enabled = true;
    rt.block_on(state.db.update_proxy_config_for_app(config))
        .unwrap();
    provider
}

#[test]
#[serial]
fn gate507_existing_opencode_route_stops_at_request_admission() {
    let (_home, _guard, state, auth) = fixture();
    seed(&auth, "selected");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let provider = legacy_opencode(&state, &rt);
    let router = crate::proxy::ProviderRouter::new(state.db.clone());
    let routes = rt.block_on(router.select_providers_with_current("opencode", Some(provider)));
    assert!(
        !routes.is_ok_and(|routes| !routes.is_empty()),
        "unapproved route selected"
    );
}

#[test]
#[serial]
fn gate507_upgrade_must_not_reactivate_opencode() {
    let (_home, _guard, state, auth) = fixture();
    seed(&auth, "selected");
    let (path, original, _, _) = write_native();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _entered = rt.enter();
    ephemeral(&rt, &state);
    let provider = legacy_opencode(&state, &rt);
    let resumed = ProviderService::resume_managed_proxy(&state, AppType::OpenCode);
    let listening = rt.block_on(state.proxy_service.is_running());
    if listening {
        rt.block_on(state.proxy_service.stop()).unwrap();
    }
    assert!(state
        .db
        .get_provider_by_id(&provider.id, "opencode")
        .unwrap()
        .is_some());
    assert_eq!(
        (
            matches!(resumed, Ok(true)),
            listening,
            fs::read(path).unwrap() != original
        ),
        (false, false, false)
    );
}

fn legacy_workbuddy(state: &AppState, credential: &CredentialRecord, connected: bool) {
    let raw = json!({
        "schemaVersion":1, "routeId":"workbuddy", "accountId":credential.identity_id,
        "legacyAccountId":credential.legacy_account_id, "provider":"xai","modelId":"grok-build",
        "credentialId":credential.credential_id, "generation":credential.generation,
        "providerId":"fyagent-xai-workbuddy-36f9183012e56a72390a0dd4", "status":"active",
        "desired":true, "connected":connected, "version":1,
        "listenAddress":"127.0.0.1", "listenPort":23456,
        "configLocator":workbuddy::subscription_config_locator()
    });
    state
        .db
        .set_workbuddy_subscription_binding(&raw.to_string())
        .unwrap();
}

#[test]
#[serial]
fn gate507_existing_workbuddy_route_rechecks_before_account_access() {
    let (home, _guard, state, _) = fixture();
    let (memory, auth) = counted_auth(&state, &home);
    legacy_workbuddy(&state, &seed(&auth, "selected"), true);
    let record = subscription::load_record(&state.db).unwrap().unwrap();
    let reads = memory.operation_count();
    let result = subscription::admit_record(&auth, &record);
    assert_eq!(
        (result.is_ok(), memory.operation_count() - reads),
        (false, 0)
    );
}

#[test]
#[serial]
fn gate507_upgrade_must_not_restart_workbuddy() {
    let (_home, _guard, state, auth) = fixture();
    legacy_workbuddy(&state, &seed(&auth, "selected"), false);
    let rt = tokio::runtime::Runtime::new().unwrap();
    ephemeral(&rt, &state);
    let result = rt.block_on(subscription::restore_workbuddy_subscription(&state, &auth));
    let listening = rt.block_on(state.proxy_service.is_running());
    let ready = subscription::load_record(&state.db)
        .unwrap()
        .unwrap()
        .is_servable();
    if listening {
        rt.block_on(state.proxy_service.stop()).unwrap();
    }
    assert_eq!(
        (
            listening,
            ready,
            result.ok().flatten().is_some_and(|record| record.connected)
        ),
        (false, false, false)
    );
}

#[test]
#[serial]
fn gate507_cli_targets_must_not_start_the_proxy_or_mutate_live_files() {
    let outcomes = ["claude", "grokbuild"].map(|target| {
        let (_home, _guard, state, auth) = fixture();
        let selected = seed(&auth, "selected");
        let path = native_target(target);
        let before = fs::read(&path).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _entered = rt.enter();
        ephemeral(&rt, &state);
        let result = ProviderService::bind_managed_proxy(
            &state,
            &auth,
            request(target, &selected.identity_id),
        );
        let running = rt.block_on(state.proxy_service.is_running());
        if running {
            rt.block_on(state.proxy_service.stop()).unwrap();
        }
        let changed = fs::read(&path).unwrap() != before;
        let saved = state.db.get_all_providers(target).unwrap().len();
        (running, changed, saved, result.err().map(|e| e.to_string()))
    });
    assert_eq!(
        outcomes,
        std::array::from_fn(|_| (false, false, 0, Some(BLOCKED.into())))
    );
}

#[test]
#[serial]
fn gate507_legacy_subscription_deeplink_cannot_even_save_a_placeholder_draft() {
    let (_home, _guard, state, auth) = fixture();
    let selected = seed(&auth, "selected");
    assert!(
        crate::parse_deeplink_url("fyagent://v1/import?resource=subscription&app=claude").is_err()
    );
    let url = format!(
        "fyagent://v1/import?resource=provider&app=claude&name=Subscription&providerType=xai_oauth&accountId={}&model=grok-build&enabled=true&activationApproved=true&endpoint=http%3A%2F%2F127.0.0.1%3A23456%2Fv1&homepage=https%3A%2F%2Fexample.test&apiKey=PROXY_MANAGED",
        selected.identity_id);
    // The v1 envelope may already have discarded providerType. An inert
    // placeholder row is a write, but is not evidence of live proxy activation.
    if let Ok(request) = crate::parse_deeplink_url(&url) {
        assert_ne!(request.activation_approved, Some(true));
        let _ = crate::import_provider_from_deeplink(&state, request);
    }
    let rows = state.db.get_all_providers("claude").unwrap();
    let routed = rows.values().any(Provider::uses_subscription_proxy);
    let selected = crate::settings::get_effective_current_provider(&state.db, &AppType::Claude)
        .unwrap()
        .is_some();
    let running = tauri::async_runtime::block_on(state.proxy_service.is_running());
    assert_eq!(
        (rows.len(), routed, selected, running),
        (0, false, false, false)
    );
}

#[test]
#[serial]
fn gate507_saved_claude_subscription_cannot_switch_back_on() {
    let (_home, _guard, state, auth) = fixture();
    seed(&auth, "selected");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _entered = rt.enter();
    ephemeral(&rt, &state);
    let path = native_target("claude");
    let before = fs::read(&path).unwrap();
    let provider = legacy_xai(
        "claude",
        json!({"env":{
            "ANTHROPIC_BASE_URL":crate::proxy::providers::XAI_SUBSCRIPTION_BASE_URL,
            "ANTHROPIC_MODEL":"grok-build","ANTHROPIC_DEFAULT_HAIKU_MODEL":"grok-build",
            "ANTHROPIC_DEFAULT_SONNET_MODEL":"grok-build","ANTHROPIC_DEFAULT_OPUS_MODEL":"grok-build"
        }}),
    );
    state.db.save_provider("claude", &provider).unwrap();
    let result = ProviderService::switch_tracked(&state, AppType::Claude, &provider.id);
    let listening = rt.block_on(state.proxy_service.is_running());
    if listening {
        rt.block_on(state.proxy_service.stop()).unwrap();
    }
    assert_eq!(
        (result.is_ok(), listening, fs::read(path).unwrap() != before),
        (false, false, false)
    );
}

#[test]
#[serial]
fn gate507_saved_codex_subscription_cannot_create_an_executable_plan() {
    let (_home, _guard, state, auth) = fixture();
    seed(&auth, "selected");
    let config = format!("model_provider = \"xai\"\nmodel = \"grok-build\"\n\n[model_providers.xai]\nname = \"Grok subscription\"\nbase_url = \"{}\"\nwire_api = \"responses\"\n", crate::proxy::providers::XAI_SUBSCRIPTION_BASE_URL);
    let _native = native_target("codex");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _entered = rt.enter();
    let mut proxy = rt.block_on(state.db.get_global_proxy_config()).unwrap();
    proxy.listen_address = "127.0.0.1".into();
    proxy.listen_port = 23456;
    rt.block_on(state.db.update_global_proxy_config(proxy))
        .unwrap();
    let mut provider = legacy_xai("codex", json!({"auth": {}, "config":config}));
    crate::codex_config::prepare_codex_provider_features_for_save(&mut provider, true).unwrap();
    assert!(ProviderService::managed_proxy_codex_shape_is_valid(
        &provider
    ));
    state.db.save_provider("codex", &provider).unwrap();
    let plan = ChangePlanService::plan_codex_switch(&state, &provider.id);
    assert!(plan.is_err(), "unapproved Codex plan issued");
}
