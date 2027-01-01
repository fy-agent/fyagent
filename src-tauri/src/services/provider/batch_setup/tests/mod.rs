#![cfg(test)]
use super::*;

mod distribution_preview;
mod targets;

fn review_spec() -> BatchSetupTargetSpec {
    BatchSetupTargetSpec {
        target: BatchSetupTargetId::Omp,
        provider_id: "example".into(),
        provider_name: "example".into(),
        base_url: "https://gateway.example.test/v1".into(),
        model_id: "test-model".into(),
        extra_model_ids: Vec::new(),
        protocol: Some(ApiProtocol::Chat),
    }
}
#[test]
#[serial_test::serial]
fn source512_batch_rejects_foreign_live_headers_and_never_returns_values() {
    let _installed = crate::agent_install::mock_configuration_targets(|_| {
        crate::agent_install::InstallationInventoryState::Single
    });
    let temp = tempfile::tempdir().unwrap();
    let _home = crate::config::TestHomeGuard::set(temp.path());
    let state = AppState::new(std::sync::Arc::new(
        crate::database::Database::memory().unwrap(),
    ));
    let mut spec = review_spec();
    spec.target = BatchSetupTargetId::Codex;
    spec.protocol = Some(ApiProtocol::Responses);
    let path = crate::codex_config::get_codex_config_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let live="model_provider='other'\n[model_providers.custom]\nhttp_headers={ 'X-Route'='private-value' }";
    std::fs::write(&path, live).unwrap();
    let preview = issue_preview(
        &state,
        BatchProviderPreviewRequest {
            targets: vec![spec.clone()],
        },
    )
    .unwrap();
    let wire = serde_json::to_value(&preview).unwrap();
    assert!(
        !preview.preview.items[0].ready,
        "must not approve foreign headers"
    );
    assert!(!wire.to_string().contains("private-value"));
    assert!(wire["items"][0]["headers"]["rows"].is_array());
    let out = apply_preview(
        &state,
        BatchProviderApplyRequest {
            targets: vec![spec],
            api_key: "synthetic-example-key".into(),
        },
        &preview.preview_id,
    )
    .unwrap();
    assert_eq!(out.outcomes[0].receipt.outcome, Outcome::NotWritten);
    assert_eq!(std::fs::read_to_string(path).unwrap(), live);
}
#[test]
#[serial_test::serial]
fn source512_file_changed_waiting_for_writer_is_not_overwritten() {
    let _installed = crate::agent_install::mock_configuration_targets(|_| {
        crate::agent_install::InstallationInventoryState::Single
    });
    super::super::tests::with_test_home(|state, _| {
        let mut spec = review_spec();
        spec.target = BatchSetupTargetId::Codex;
        spec.protocol = Some(ApiProtocol::Responses);
        let path = crate::codex_config::get_codex_config_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let first = issue_preview(
            state,
            BatchProviderPreviewRequest {
                targets: vec![spec.clone()],
            },
        )
        .unwrap();
        assert!(first.preview.items[0].ready);
        EDIT_WAITING_TARGET.set(true);
        let result = apply_preview(
            state,
            BatchProviderApplyRequest {
                targets: vec![spec],
                api_key: "synthetic-test-key".into(),
            },
            &first.preview_id,
        )
        .unwrap();
        assert_eq!(result.outcomes[0].receipt.outcome, Outcome::NotWritten);
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "model='later-change'"
        );
    });
}

#[test]
#[serial_test::serial]
fn review_batch_omp_rollback_receipt() {
    let _env = crate::omp_config::test_support::TestOmpEnv::new();
    crate::omp_config::test_support::arm_config_write_fault();
    let failed = apply_omp(&review_spec(), "synthetic-test");
    assert_eq!(failed.receipt.outcome, Outcome::RollbackVerified);
    assert_eq!(failed.receipt.reason, "permission_denied");
    crate::omp_config::test_support::arm_config_write_fault_with_external_models(
        b"providers: {}\n".to_vec(),
    );
    let failed = apply_omp(&review_spec(), "synthetic-test");
    assert_eq!(failed.receipt.outcome, Outcome::RollbackFailed);
}

#[test]
#[serial_test::serial]
fn review_postwrite_rows_unavailable_keeps_snapshot() {
    let result = super::super::tests::with_test_home(|state, _| {
        let mut spec = review_spec();
        spec.target = BatchSetupTargetId::Codex;
        spec.protocol = Some(ApiProtocol::Responses);
        super::super::snapshot::FAIL_ROWS_AFTER_WRITE.set(true);
        apply_codex_or_grok(
            state,
            AppType::Codex,
            &spec,
            "synthetic-example-key",
            || true,
        )
    });
    assert_eq!(result.receipt.outcome, Outcome::Unknown);
    assert!(result.receipt.snapshot_id.is_some());
}

#[test]
#[serial_test::serial]
fn review_preview_before_same_name_creation_is_stale() {
    let _installed = crate::agent_install::mock_configuration_targets(|_| {
        crate::agent_install::InstallationInventoryState::Single
    });
    let temp = tempfile::tempdir().unwrap();
    let _home = crate::config::TestHomeGuard::set(temp.path());
    let state = AppState::new(std::sync::Arc::new(
        crate::database::Database::memory().unwrap(),
    ));
    let mut spec = review_spec();
    spec.target = BatchSetupTargetId::Opencode;
    let preview = issue_preview(
        &state,
        BatchProviderPreviewRequest {
            targets: vec![spec.clone()],
        },
    )
    .unwrap();
    assert!(preview.preview.items[0].ready);
    assert_eq!(
        apply_opencode(&spec, "synthetic-external-key").status,
        BatchTargetStatus::Applied
    );
    let current = get_opencode_model_snapshot().unwrap().revision;
    let result = apply_preview(
        &state,
        BatchProviderApplyRequest {
            targets: vec![spec],
            api_key: "synthetic-replacement".into(),
        },
        &preview.preview_id,
    )
    .unwrap();
    assert_eq!(result.outcomes[0].receipt.outcome, Outcome::NotWritten);
    assert_eq!(result.outcomes[0].receipt.reason, "preview_stale");
    assert_eq!(get_opencode_model_snapshot().unwrap().revision, current);
}

#[test]
#[serial_test::serial]
fn review_native_ticket_is_single_use_and_binds_the_ordered_request() {
    let _installed = crate::agent_install::mock_configuration_targets(|_| {
        crate::agent_install::InstallationInventoryState::Single
    });
    let _env = crate::omp_config::test_support::TestOmpEnv::new();
    let state = AppState::new(std::sync::Arc::new(
        crate::database::Database::memory().unwrap(),
    ));
    let request = BatchProviderPreviewRequest {
        targets: vec![review_spec()],
    };
    let apply = BatchProviderApplyRequest {
        targets: request.targets.clone(),
        api_key: "synthetic-test-credential".into(),
    };
    let first = issue_preview(&state, request.clone()).unwrap();
    let json = serde_json::to_value(&first).unwrap();
    assert_eq!(json["previewId"], first.preview_id);
    assert_eq!(json["items"][0]["ready"], true);
    assert_eq!(
        apply_preview(&state, apply.clone(), &first.preview_id)
            .unwrap()
            .outcomes[0]
            .receipt
            .outcome,
        Outcome::Confirmed
    );
    let next = issue_preview(&state, request.clone()).unwrap();
    assert!(next.preview.items[0].warning.is_some());
    let mut changed = apply.clone();
    changed.targets[0].base_url = "https://other.example.test/v1".into();
    assert_eq!(
        apply_preview(&state, changed, &next.preview_id)
            .unwrap()
            .outcomes[0]
            .receipt
            .reason,
        "preview_stale"
    );
    assert_eq!(
        apply_preview(&state, apply.clone(), &next.preview_id)
            .unwrap()
            .outcomes[0]
            .receipt
            .reason,
        "preview_stale"
    );
    let expired = issue_preview(&state, request).unwrap();
    PREVIEWS
        .lock()
        .unwrap()
        .iter_mut()
        .find(|ticket| ticket.id == expired.preview_id)
        .unwrap()
        .issued -= std::time::Duration::from_secs(301);
    assert_eq!(
        apply_preview(&state, apply, &expired.preview_id)
            .unwrap()
            .outcomes[0]
            .receipt
            .reason,
        "preview_stale"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn workbuddy_batch_reports_snapshot_contention_before_writing() {
    let temp = tempfile::tempdir().unwrap();
    let _home = crate::config::TestHomeGuard::set(temp.path());
    let mut spec = review_spec();
    spec.target = BatchSetupTargetId::Workbuddy;
    let paths = crate::services::workbuddy::current_paths();
    let _held = crate::services::change_snapshot::SnapshotDraft::capture(
        "model_save",
        "WorkBuddy",
        vec!["workbuddy".into()],
        vec![paths.models.clone()],
    )
    .unwrap();
    let result = apply_workbuddy(&spec, "synthetic-private-key");
    assert_eq!(
        result.receipt,
        TargetReceipt::failure(
            "workbuddy",
            Stage::Lock,
            "lock_unavailable",
            Outcome::NotWritten
        )
        .revisions("missing", None)
    );
    assert!(!paths.models.exists());
    assert!(!paths.backup.exists());
    assert!(!serde_json::to_string(&result)
        .unwrap()
        .contains("synthetic-private-key"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn workbuddy_batch_reports_invalid_request_without_exposing_the_input() {
    let temp = tempfile::tempdir().unwrap();
    let _home = crate::config::TestHomeGuard::set(temp.path());
    let mut spec = review_spec();
    spec.target = BatchSetupTargetId::Workbuddy;
    spec.base_url = "not-a-url".into();
    let result = apply_workbuddy(&spec, "synthetic-private-key");
    assert_eq!(result.receipt.stage, Stage::PathPolicy);
    assert_eq!(result.receipt.reason, "invalid_request");
    assert_eq!(result.receipt.outcome, Outcome::NotWritten);
    assert_eq!(result.receipt.before_revision, "missing");
    let serialized = serde_json::to_string(&result).unwrap();
    assert!(!serialized.contains("synthetic-private-key"));
    assert!(!serialized.contains(&spec.base_url));
    assert!(!crate::services::workbuddy::current_paths().models.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn review_workbuddy_same_id_changed_key_is_not_confirmed() {
    let temp = tempfile::tempdir().unwrap();
    let _home = crate::config::TestHomeGuard::set(temp.path());
    let mut spec = review_spec();
    spec.target = BatchSetupTargetId::Workbuddy;
    EDIT_WORKBUDDY_AFTER_WRITE.set(true);
    let result = apply_workbuddy(&spec, "synthetic-original-key");
    assert_ne!(result.receipt.outcome, Outcome::Confirmed);
    assert!(result.receipt.snapshot_id.is_some());
}

#[test]
fn normalizes_and_trims_pasted_api_key_with_zeroizing() {
    let key = normalize_batch_api_key("  \n sk-batch-example-123 \t\r\n ").unwrap();
    assert_eq!(key.as_str(), "sk-batch-example-123");
    assert!(normalize_batch_api_key("   \n\t ").is_err());
    assert!(normalize_batch_api_key("sk-bad\0key").is_err());
}

#[test]
#[serial_test::serial]
fn batch_failure_compensates_prior_omp_target() {
    let _installed = crate::agent_install::mock_configuration_targets(|_| {
        crate::agent_install::InstallationInventoryState::Single
    });
    let _env = crate::omp_config::test_support::TestOmpEnv::new();
    let state = AppState::new(std::sync::Arc::new(
        crate::database::Database::memory().unwrap(),
    ));
    let first = BatchSetupTargetSpec {
        target: BatchSetupTargetId::Omp,
        provider_id: "example".into(),
        provider_name: "example".into(),
        base_url: "https://gateway.example.test/v1".into(),
        model_id: "test-model".into(),
        extra_model_ids: Vec::new(),
        protocol: Some(ApiProtocol::Chat),
    };
    let mut invalid = first.clone();
    invalid.target = BatchSetupTargetId::Grokbuild;
    invalid.base_url.clear();
    let result = apply_batch_provider_setup(
        &state,
        BatchProviderApplyRequest {
            api_key: "test-synthetic".into(),
            targets: vec![first, invalid],
        },
    )
    .unwrap();
    assert_eq!(result.outcomes[1].receipt.outcome, Outcome::NotWritten);
    assert_eq!(
        result.outcomes[0].receipt.outcome,
        Outcome::RollbackVerified
    );
    let now = omp_config::read_omp_config().unwrap();
    assert_eq!(now.models_revision, "missing");
    assert_eq!(now.config_revision, "missing");
}

#[test]
#[serial_test::serial]
fn omp_target_applies_and_rolls_back_cleanly_in_isolation() {
    let _installed = crate::agent_install::mock_configuration_targets(|_| {
        crate::agent_install::InstallationInventoryState::Single
    });
    let home = tempfile::tempdir().unwrap();
    let models_path = home.path().join(".omp").join("agent").join("models.yml");
    let _env =
        crate::omp_config::test_support::TestOmpEnv::with_input(home, None, None, None, None, None);
    let spec = BatchSetupTargetSpec {
        target: BatchSetupTargetId::Omp,
        provider_id: "deepseek".to_string(),
        provider_name: "DeepSeek".to_string(),
        base_url: "https://api.deepseek.com/v1".to_string(),
        model_id: "deepseek-v4-pro".to_string(),
        extra_model_ids: vec!["deepseek-flash".to_string()],
        protocol: Some(ApiProtocol::Chat),
    };
    let state = AppState::new(std::sync::Arc::new(
        crate::database::Database::memory().unwrap(),
    ));
    let preview = preview_batch_provider_setup(
        &state,
        BatchProviderPreviewRequest {
            targets: vec![spec.clone()],
        },
    )
    .unwrap();
    assert!(preview.items[0].ready);

    let outcome = apply_omp(&spec, "sk-test-omp-batch");
    assert_eq!(outcome.status, BatchTargetStatus::Applied);

    let readback = omp_config::read_omp_config().unwrap();
    assert_eq!(
        readback.default_model.as_deref(),
        Some("fyagent-deepseek/deepseek-v4-pro")
    );
    assert_eq!(readback.providers[0].models.len(), 2);

    // Passing the already-prefixed provider_id (e.g. from model_overview rotation/clone)
    // must update in place without creating `fyagent-fyagent-deepseek` or leaking the old key.
    let rotate_spec = BatchSetupTargetSpec {
        provider_id: "fyagent-deepseek".to_string(),
        ..spec.clone()
    };
    let rotated = apply_omp(&rotate_spec, "sk-test-omp-rotated");
    assert_eq!(rotated.status, BatchTargetStatus::Applied);
    let after_rotate = omp_config::read_omp_config().unwrap();
    assert_eq!(after_rotate.providers.len(), 1);
    assert_eq!(after_rotate.providers[0].id, "fyagent-deepseek");
    assert_eq!(
        after_rotate.default_model.as_deref(),
        Some("fyagent-deepseek/deepseek-v4-pro")
    );
    let raw_models = std::fs::read_to_string(models_path).unwrap();
    assert!(!raw_models.contains("fyagent-fyagent-"));
    assert!(!raw_models.contains("sk-test-omp-batch"));
    assert!(raw_models.contains("sk-test-omp-rotated"));

    // Fault inject config write on a second update: omp must fail cleanly and preserve the first write!
    crate::omp_config::test_support::arm_config_write_fault();
    let second_spec = BatchSetupTargetSpec {
        model_id: "deepseek-flash".to_string(),
        ..spec
    };
    let failed = apply_omp(&second_spec, "sk-test-omp-batch-2");
    assert_eq!(failed.status, BatchTargetStatus::Failed);

    let after_fail = omp_config::read_omp_config().unwrap();
    assert_eq!(
        after_fail.default_model.as_deref(),
        Some("fyagent-deepseek/deepseek-v4-pro")
    );
}

#[test]
#[serial_test::serial]
fn opencode_target_creates_fresh_provider_and_updates_idempotently() {
    let temp = tempfile::tempdir().unwrap();
    let prev_home = std::env::var_os("FYAGENT_TEST_HOME");
    let prev_settings = crate::settings::get_settings();
    std::env::set_var("FYAGENT_TEST_HOME", temp.path());
    crate::settings::replace_settings_in_memory_for_test(Default::default());

    let spec = BatchSetupTargetSpec {
        target: BatchSetupTargetId::Opencode,
        provider_id: "zhipu".to_string(),
        provider_name: "智谱 GLM (BigModel)".to_string(),
        base_url: "https://open.bigmodel.cn/api/paas/v4".to_string(),
        model_id: "glm-5".to_string(),
        extra_model_ids: vec!["glm-5-turbo".to_string()],
        protocol: Some(ApiProtocol::Chat),
    };

    // First run on fresh empty OpenCode home -> must create "zhipu" cleanly
    let first = apply_opencode(&spec, "sk-zhipu-first-key");
    assert_eq!(first.status, BatchTargetStatus::Applied);
    let snap1 = get_opencode_model_snapshot().unwrap();
    assert_eq!(snap1.providers.len(), 1);
    assert_eq!(snap1.providers[0].id, "zhipu");
    assert_eq!(snap1.providers[0].name, "智谱 GLM (BigModel)");
    assert_eq!(snap1.providers[0].model_ids.len(), 2);

    // Second run with same preset -> must update existing "zhipu" provider idempotently
    let second = apply_opencode(&spec, "sk-zhipu-rotated-key");
    assert_eq!(second.status, BatchTargetStatus::Applied);
    let snap2 = get_opencode_model_snapshot().unwrap();
    assert_eq!(snap2.providers.len(), 1);
    assert_eq!(snap2.providers[0].id, "zhipu");

    crate::settings::replace_settings_in_memory_for_test(prev_settings);
    match prev_home {
        Some(v) => std::env::set_var("FYAGENT_TEST_HOME", v),
        None => std::env::remove_var("FYAGENT_TEST_HOME"),
    }
}

#[test]
#[serial_test::serial]
fn batch_setup_preserves_unrelated_user_fields_in_opencode_and_omp() {
    // 1) OpenCode: pre-existing custom fields and an unrelated user provider must survive batch sync.
    let temp = tempfile::tempdir().unwrap();
    let prev_home = std::env::var_os("FYAGENT_TEST_HOME");
    let prev_settings = crate::settings::get_settings();
    std::env::set_var("FYAGENT_TEST_HOME", temp.path());
    crate::settings::replace_settings_in_memory_for_test(Default::default());

    let opencode_dir = temp.path().join(".config").join("opencode");
    std::fs::create_dir_all(&opencode_dir).unwrap();
    let opencode_path = opencode_dir.join("opencode.json");
    std::fs::write(
        &opencode_path,
        serde_json::json!({
            "$schema": "https://opencode.ai/config.json",
            "theme": "ocean-custom",
            "userManualFlag": true,
            "provider": {
                "my-local-ollama": {
                    "npm": "@ai-sdk/openai-compatible",
                    "name": "Local Ollama",
                    "options": { "baseURL": "http://127.0.0.1:11434/v1" },
                    "models": { "qwen-local": { "name": "qwen-local" } }
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    let oc_spec = BatchSetupTargetSpec {
        target: BatchSetupTargetId::Opencode,
        provider_id: "deepseek".to_string(),
        provider_name: "DeepSeek".to_string(),
        base_url: "https://api.deepseek.com/v1".to_string(),
        model_id: "deepseek-v4-pro".to_string(),
        extra_model_ids: vec![],
        protocol: Some(ApiProtocol::Chat),
    };
    let oc_outcome = apply_opencode(&oc_spec, "sk-preserve-fields-oc");
    assert_eq!(oc_outcome.status, BatchTargetStatus::Applied);

    let oc_after: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&opencode_path).unwrap()).unwrap();
    assert_eq!(oc_after["theme"], "ocean-custom");
    assert_eq!(oc_after["userManualFlag"], true);
    assert_eq!(
        oc_after["provider"]["my-local-ollama"]["name"],
        "Local Ollama"
    );
    assert!(oc_after["provider"]["deepseek"].is_object());

    crate::settings::replace_settings_in_memory_for_test(prev_settings);
    match prev_home {
        Some(v) => std::env::set_var("FYAGENT_TEST_HOME", v),
        None => std::env::remove_var("FYAGENT_TEST_HOME"),
    }

    // 2) omp: pre-existing comments, unrelated provider, and custom config keys must survive batch sync.
    let home = tempfile::tempdir().unwrap();
    let agent_dir = home.path().join(".omp").join("agent");
    let models_path = agent_dir.join("models.yml");
    let config_path = agent_dir.join("config.yml");
    let _env =
        crate::omp_config::test_support::TestOmpEnv::with_input(home, None, None, None, None, None);
    std::fs::create_dir_all(models_path.parent().unwrap()).unwrap();
    std::fs::write(
            &models_path,
            "# keep-my-custom-comment\nproviders:\n  hand-edited:\n    baseUrl: https://hand.example/v1\n    api: openai-completions\n    models:\n      - id: custom-hand-model\n",
        )
        .unwrap();
    std::fs::write(
            &config_path,
            "# keep-config-comment\ntelemetry: false\nmodelRoles:\n  default: hand-edited/custom-hand-model\n",
        )
        .unwrap();

    let omp_spec = BatchSetupTargetSpec {
        target: BatchSetupTargetId::Omp,
        provider_id: "deepseek".to_string(),
        provider_name: "DeepSeek".to_string(),
        base_url: "https://api.deepseek.com/v1".to_string(),
        model_id: "deepseek-v4-pro".to_string(),
        extra_model_ids: vec![],
        protocol: Some(ApiProtocol::Chat),
    };
    let omp_outcome = apply_omp(&omp_spec, "sk-preserve-fields-omp");
    assert_eq!(omp_outcome.status, BatchTargetStatus::Applied);

    let models_raw = std::fs::read_to_string(&models_path).unwrap();
    let config_raw = std::fs::read_to_string(&config_path).unwrap();
    assert!(models_raw.contains("# keep-my-custom-comment"));
    assert!(models_raw.contains("hand-edited"));
    assert!(models_raw.contains("custom-hand-model"));
    assert!(config_raw.contains("# keep-config-comment"));
    assert!(config_raw.contains("telemetry: false"));
}
