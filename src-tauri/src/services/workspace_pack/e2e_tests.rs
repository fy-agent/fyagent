//! Real end-to-end integration tests for Wave 1 + Wave 2.
//!
//! Exercises live loopback HTTP probing, cross-app cloning, key rotation,
//! old-PC -> `.fyagent-pack` (<=100 MiB) -> brand-new-PC restore, all inside
//! completely isolated temporary `HOME` directories and in-memory SQLite DBs.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use serde_json::{json, Value};

use crate::{
    app_config::{AppType, InstalledSkill, McpApps, McpServer, SkillApps},
    database::Database,
    prompt::Prompt,
    services::{
        mcp::McpService,
        prompt::PromptService,
        provider::{
            batch_setup::{
                apply_batch_provider_setup, BatchProviderApplyRequest, BatchSetupTargetId,
                BatchSetupTargetSpec, BatchTargetStatus,
            },
            custom_templates::{
                list_custom_gateway_templates, save_custom_gateway_template,
                SaveCustomGatewayTemplateRequest,
            },
            model_overview::{
                apply_api_key_rotation, apply_clone_model_config, get_model_health_overview,
                preview_api_key_rotation, preview_clone_model_config, ApiKeyRotationApplyRequest,
                ApiKeyRotationPreviewRequest, CloneModelConfigRequest, ModelCredentialSource,
            },
        },
        provider_api::ApiProtocol,
        saved_model_probe::{probe_saved_model, SavedModelProbeCategory, SavedModelProbeRequest},
        skill::SkillService,
        workspace_pack::{
            apply_workspace_pack_import, export_workspace_pack, inspect_workspace_pack,
            preview_workspace_pack_export,
            schema::{
                decode_pack_container, encode_pack_container_from_json,
                serialize_payload_with_sha256, PackSectionCounts, ProjectedSkillEntry,
                ProjectedSkillFile, SessionProjectionMode, WorkspacePackManifest,
                WorkspacePackPayload, HARD_LIMIT_BYTES, PACK_MAGIC, PACK_SCHEMA,
            },
            WorkspacePackExportOptions, WorkspacePackExportRequest, WorkspacePackImportOutcome,
            WorkspacePackImportRequest, WorkspacePackInspectRequest,
        },
    },
    store::AppState,
};

struct IsolatedHomeGuard {
    _dir: tempfile::TempDir,
    path: PathBuf,
    prev_test_home: Option<String>,
    prev_home: Option<String>,
}

impl IsolatedHomeGuard {
    fn new(prefix: &str) -> Self {
        let dir = tempfile::Builder::new()
            .prefix(prefix)
            .tempdir()
            .expect("create isolated temp home");
        let path = fs::canonicalize(dir.path()).unwrap_or_else(|_| dir.path().to_path_buf());
        let prev_test_home = std::env::var("FYAGENT_TEST_HOME").ok();
        let prev_home = std::env::var("HOME").ok();
        std::env::set_var("FYAGENT_TEST_HOME", &path);
        std::env::set_var("HOME", &path);
        Self {
            _dir: dir,
            path,
            prev_test_home,
            prev_home,
        }
    }

    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for IsolatedHomeGuard {
    fn drop(&mut self) {
        match &self.prev_test_home {
            Some(v) => std::env::set_var("FYAGENT_TEST_HOME", v),
            None => std::env::remove_var("FYAGENT_TEST_HOME"),
        }
        match &self.prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
    }
}

async fn spawn_mock_gateway(
    expected_key: Arc<Mutex<String>>,
) -> (String, tokio::task::JoinHandle<()>) {
    async fn handle_probe(
        State(expected): State<Arc<Mutex<String>>>,
        headers: HeaderMap,
    ) -> (StatusCode, Json<Value>) {
        let want = expected.lock().unwrap().clone();
        let bearer = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .map(str::trim);
        let x_api = headers
            .get("x-api-key")
            .and_then(|v| v.to_str().ok())
            .map(str::trim);
        if bearer == Some(want.as_str()) || x_api == Some(want.as_str()) {
            (
                StatusCode::OK,
                Json(json!({
                    "id": "resp_ok",
                    "choices": [{ "message": { "content": "ok" } }],
                    "output": [{
                        "type": "message",
                        "content": [{ "type": "output_text", "text": "ok" }]
                    }],
                    "content": [{ "type": "text", "text": "ok" }],
                })),
            )
        } else {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": { "message": "invalid api key" } })),
            )
        }
    }

    let app = Router::new()
        .route("/v1/chat/completions", post(handle_probe))
        .route("/v1/responses", post(handle_probe))
        .route("/v1/messages", post(handle_probe))
        .with_state(expected_key);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback gateway");
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://127.0.0.1:{}/v1", addr.port()), handle)
}

#[tokio::test]
#[serial_test::serial]
async fn wave1_e2e_health_probe_clone_and_key_rotation_against_live_loopback_gateway() {
    let _installed = crate::agent_install::mock_configuration_targets(|_| {
        crate::agent_install::InstallationInventoryState::Single
    });
    let home = IsolatedHomeGuard::new("fyagent-e2e-wave1-");
    let state = AppState::new(Arc::new(Database::memory().expect("in-memory db")));

    let active_key = Arc::new(Mutex::new("sk-initial-e2e-key".to_string()));
    let (base_url, server_handle) = spawn_mock_gateway(Arc::clone(&active_key)).await;

    // 1. Batch-setup Codex with the initial key.
    let setup_res = apply_batch_provider_setup(
        &state,
        BatchProviderApplyRequest {
            api_key: "sk-initial-e2e-key".to_string(),
            targets: vec![BatchSetupTargetSpec {
                target: BatchSetupTargetId::Codex,
                provider_id: "e2e-gw".to_string(),
                provider_name: "E2E Gateway".to_string(),
                base_url: base_url.clone(),
                model_id: "gpt-5.4-mini".to_string(),
                extra_model_ids: Vec::new(),
                protocol: Some(ApiProtocol::Responses),
            }],
        },
    )
    .expect("setup codex");
    assert_eq!(setup_res.outcomes[0].status, BatchTargetStatus::Applied);

    // 2. Verify overview reports configured Codex without leaking any secret key.
    let overview = get_model_health_overview(&state).expect("health overview");
    let overview_json = serde_json::to_string(&overview).unwrap();
    assert!(!overview_json.contains("sk-initial-e2e-key"));
    let codex_snap = overview
        .targets
        .iter()
        .find(|t| t.target == BatchSetupTargetId::Codex)
        .unwrap();
    assert!(codex_snap.configured);
    assert_eq!(codex_snap.credential_source, ModelCredentialSource::ApiKey);
    assert!(codex_snap.can_probe && codex_snap.can_clone_source && codex_snap.can_rotate_key);

    // 3. Real HTTP probe on Codex succeeds against live loopback server.
    let probe1 = probe_saved_model(
        &state,
        SavedModelProbeRequest {
            target: BatchSetupTargetId::Codex,
            provider_id: codex_snap.provider_id.clone(),
            model_id: "gpt-5.4-mini".to_string(),
        },
    )
    .await
    .expect("probe codex");
    assert!(probe1.ok, "probe failed: {:?}", probe1);
    assert_eq!(probe1.category, SavedModelProbeCategory::Ok);

    // 4. Clone Codex -> OpenCode & omp; verify files landed and live probes pass.
    let clone_req = CloneModelConfigRequest {
        source_target: BatchSetupTargetId::Codex,
        destination_targets: vec![BatchSetupTargetId::Opencode, BatchSetupTargetId::Omp],
        model_id_override: None,
        base_url_overrides: Default::default(),
    };
    let clone_preview =
        preview_clone_model_config(&state, clone_req.clone()).expect("preview clone");
    assert_eq!(clone_preview.preview.items.len(), 2);
    for item in &clone_preview.preview.items {
        assert!(
            item.ready,
            "preview {:?}: {:?}, {:?}",
            item.target,
            item.warning,
            item.headers.as_ref()
        );
    }

    // A manual edit on one client invalidates that destination alone.
    let opencode = home.path().join(".config/opencode/opencode.json");
    fs::create_dir_all(opencode.parent().unwrap()).unwrap();
    fs::write(&opencode, r#"{"theme":"some-user-theme"}"#).unwrap();
    let partial =
        apply_clone_model_config(&state, clone_req.clone(), &clone_preview.preview_id).unwrap();
    assert_eq!(partial.outcomes[0].status, BatchTargetStatus::Failed);
    assert_eq!(
        fs::read_to_string(&opencode).unwrap(),
        r#"{"theme":"some-user-theme"}"#
    );
    assert_eq!(partial.outcomes[1].status, BatchTargetStatus::Applied);
    let mut retry = clone_req.clone();
    retry.destination_targets.truncate(1);
    let clone_preview = preview_clone_model_config(&state, retry.clone()).unwrap();
    let clone_apply = apply_clone_model_config(&state, retry.clone(), &clone_preview.preview_id)
        .expect("apply clone");
    for item in &clone_apply.outcomes {
        assert_eq!(
            item.status,
            BatchTargetStatus::Applied,
            "apply {:?}: {:?}, {:?}",
            item.target,
            item.receipt.stage,
            item.receipt.outcome
        );
    }
    let replay =
        apply_clone_model_config(&state, retry.clone(), &clone_preview.preview_id).unwrap();
    assert!(replay
        .outcomes
        .iter()
        .all(|o| o.status == BatchTargetStatus::Failed));
    assert!(home.path().join(".config/opencode/opencode.json").is_file());
    assert!(home.path().join(".omp/agent/models.yml").is_file());

    // Fetch refreshed overview to grab exact provider IDs for OpenCode and omp.
    let overview_after_clone = get_model_health_overview(&state).expect("overview after clone");
    let omp_snap = overview_after_clone
        .targets
        .iter()
        .find(|t| t.target == BatchSetupTargetId::Omp)
        .unwrap();
    assert!(omp_snap.configured && omp_snap.provider_id.is_some());
    assert!(
        fs::read_to_string(home.path().join(".omp/agent/models.yml"))
            .unwrap()
            .contains("openai-responses")
    );

    let omp_probe = probe_saved_model(
        &state,
        SavedModelProbeRequest {
            target: BatchSetupTargetId::Omp,
            provider_id: omp_snap.provider_id.clone(),
            model_id: "gpt-5.4-mini".to_string(),
        },
    )
    .await
    .expect("probe cloned omp");
    assert!(omp_probe.ok, "omp probe failed: {:?}", omp_probe);

    // Inject a custom advanced TOML setting on the active Codex provider to verify
    // API key rotation updates IN PLACE without wiping custom settings or provider ID.
    let orig_codex_id = codex_snap.provider_id.clone().expect("codex provider id");
    {
        let mut stored = state
            .db
            .get_provider_by_id(&orig_codex_id, AppType::Codex.as_str())
            .unwrap()
            .expect("stored codex provider");
        let existing_cfg = stored.settings_config["config"]
            .as_str()
            .unwrap_or("")
            .to_string();
        stored.settings_config["config"] =
            Value::String(format!("{existing_cfg}\nsupports_websockets = true\n"));
        state
            .db
            .save_provider(AppType::Codex.as_str(), &stored)
            .expect("save custom codex setting");
    }

    // 5. Simulate gateway rotating API key: old probe must now fail with RemoteUnauthorized (401).
    *active_key.lock().unwrap() = "sk-rotated-e2e-key".to_string();
    let stale_probe = probe_saved_model(
        &state,
        SavedModelProbeRequest {
            target: BatchSetupTargetId::Codex,
            provider_id: Some(orig_codex_id.clone()),
            model_id: "gpt-5.4-mini".to_string(),
        },
    )
    .await
    .expect("probe with stale key");
    assert!(!stale_probe.ok);
    assert_eq!(
        stale_probe.category,
        SavedModelProbeCategory::RemoteUnauthorized
    );
    assert_eq!(stale_probe.http_status, Some(401));

    let old_source = preview_clone_model_config(&state, retry.clone()).unwrap();
    assert!(old_source.preview.items[0].ready);
    // 6. One-click key rotation across Codex, OpenCode, omp restores 200 OK everywhere
    // without wiping Codex custom settings or duplicating `fyagent-fyagent-` in omp.
    let rot_targets = vec![
        BatchSetupTargetId::Codex,
        BatchSetupTargetId::Opencode,
        BatchSetupTargetId::Omp,
    ];
    let rot_preview = preview_api_key_rotation(
        &state,
        ApiKeyRotationPreviewRequest {
            targets: rot_targets.clone(),
        },
    )
    .expect("preview rotation");
    assert_eq!(rot_preview.items.len(), 3);
    assert!(rot_preview.items.iter().all(|item| item.ready));

    let rot_apply = apply_api_key_rotation(
        &state,
        ApiKeyRotationApplyRequest {
            api_key: "  sk-rotated-e2e-key  ".to_string(),
            targets: rot_targets,
        },
    )
    .expect("apply rotation");
    assert!(rot_apply
        .outcomes
        .iter()
        .all(|o| o.status == BatchTargetStatus::Applied));

    let previous = apply_clone_model_config(&state, retry.clone(), &old_source.preview_id).unwrap();
    assert_eq!(previous.outcomes[0].status, BatchTargetStatus::Failed);
    let mut foreign = retry;
    foreign.base_url_overrides.insert(
        BatchSetupTargetId::Opencode,
        "https://unrelated.example.invalid/v1".into(),
    );
    assert!(preview_clone_model_config(&state, foreign).is_err());
    // Verify Codex kept original provider ID + custom `supports_websockets = true`.
    let rotated_codex_id = state
        .db
        .get_current_provider(AppType::Codex.as_str())
        .unwrap()
        .expect("current codex id");
    assert_eq!(rotated_codex_id, orig_codex_id);
    let rotated_codex_toml =
        fs::read_to_string(home.path().join(".codex/config.toml")).expect("codex config.toml");
    assert!(rotated_codex_toml.contains("supports_websockets = true"));

    // Verify omp has ZERO `fyagent-fyagent-` duplicate prefix and ZERO leaked old key.
    let rotated_omp_yml =
        fs::read_to_string(home.path().join(".omp/agent/models.yml")).expect("omp models.yml");
    assert!(!rotated_omp_yml.contains("fyagent-fyagent-"));
    assert!(!rotated_omp_yml.contains("sk-initial-e2e-key"));
    assert!(rotated_omp_yml.contains("sk-rotated-e2e-key"));

    let overview_after_rot = get_model_health_overview(&state).expect("overview after rotation");
    for target in [
        BatchSetupTargetId::Codex,
        BatchSetupTargetId::Opencode,
        BatchSetupTargetId::Omp,
    ] {
        let snap = overview_after_rot
            .targets
            .iter()
            .find(|t| t.target == target)
            .unwrap();
        let ok_probe = probe_saved_model(
            &state,
            SavedModelProbeRequest {
                target,
                provider_id: snap.provider_id.clone(),
                model_id: "gpt-5.4-mini".to_string(),
            },
        )
        .await
        .expect("probe after rotation");
        assert!(
            ok_probe.ok,
            "target {target:?} failed after rotation: {ok_probe:?}"
        );
    }

    server_handle.abort();
}

#[test]
#[serial_test::serial]
fn wave2_e2e_old_pc_to_encrypted_pack_under_100mib_to_fresh_new_pc() {
    let _installed = crate::agent_install::mock_configuration_targets(|_| {
        crate::agent_install::InstallationInventoryState::Single
    });
    let pack_dir = tempfile::tempdir().expect("pack exchange dir");
    let pack_path = pack_dir.path().join("portable-hardware.fyagent-pack");

    // ── Phase 1: Old PC setup & export ──
    {
        let _old_home = IsolatedHomeGuard::new("fyagent-e2e-oldpc-");
        let old_state = AppState::new(Arc::new(Database::memory().expect("old pc db")));

        // Models (Codex + omp)
        let setup = apply_batch_provider_setup(
            &old_state,
            BatchProviderApplyRequest {
                api_key: "sk-old-pc-secret-999".to_string(),
                targets: vec![
                    BatchSetupTargetSpec {
                        target: BatchSetupTargetId::Codex,
                        provider_id: "corp-gw".to_string(),
                        provider_name: "Corp Gateway".to_string(),
                        base_url: "https://gateway.corp.example/v1".to_string(),
                        model_id: "gpt-5.4".to_string(),
                        extra_model_ids: Vec::new(),
                        protocol: Some(ApiProtocol::Responses),
                    },
                    BatchSetupTargetSpec {
                        target: BatchSetupTargetId::Omp,
                        provider_id: "corp-gw".to_string(),
                        provider_name: "Corp Gateway".to_string(),
                        base_url: "https://gateway.corp.example/v1".to_string(),
                        model_id: "gpt-5.4".to_string(),
                        extra_model_ids: Vec::new(),
                        protocol: Some(ApiProtocol::Chat),
                    },
                ],
            },
        )
        .expect("old pc model setup");
        assert!(setup
            .outcomes
            .iter()
            .all(|o| o.status == BatchTargetStatus::Applied));

        // Custom gateway template
        save_custom_gateway_template(
            &old_state.db,
            SaveCustomGatewayTemplateRequest {
                id: None,
                name: "内部聚合网关".to_string(),
                summary: "团队共享".to_string(),
                base_url: "https://gateway.corp.example/v1".to_string(),
                anthropic_base_url: Some("https://gateway.corp.example/anthropic".to_string()),
                default_model_id: "gpt-5.4".to_string(),
                codex_protocol: Some(ApiProtocol::Responses),
                api_key_url: None,
            },
        )
        .expect("save custom template");

        // This export fixture assumes Claude was initialized on the old PC.
        // A clean user home must not opt an absent target into synchronization.
        fs::create_dir_all(crate::config::get_claude_config_dir()).unwrap();
        // MCP server with sensitive env token (must be encrypted, NEVER plaintext in pack!)
        McpService::upsert_server(
            &old_state,
            McpServer {
                id: "fs-mcp".to_string(),
                name: "Filesystem MCP".to_string(),
                server: json!({
                    "command": "npx",
                    "args": ["-y", "@modelcontextprotocol/server-filesystem", "."],
                    "env": {
                        "GITHUB_TOKEN": "ghp_e2e_secret_token_999"
                    }
                }),
                apps: McpApps {
                    claude: true,
                    codex: true,
                    ..Default::default()
                },
                description: Some("Local FS tools".to_string()),
                homepage: None,
                docs: None,
                tags: vec!["dev".to_string()],
            },
        )
        .expect("upsert mcp");

        // Global prompt
        PromptService::upsert_prompt(
            &old_state,
            AppType::Claude,
            "p-main",
            Prompt {
                id: "p-main".to_string(),
                name: "全局规范".to_string(),
                content: "# Rules\nAlways write concise Rust.".to_string(),
                description: None,
                enabled: true,
                created_at: None,
                updated_at: None,
            },
        )
        .expect("upsert prompt");

        // Text skill + ignored `.git` + oversized binary blob (must NOT enter pack!)
        let ssot = SkillService::get_ssot_dir().expect("ssot dir");
        let skill_dir = ssot.join("my-deploy-skill");
        fs::create_dir_all(skill_dir.join(".git")).unwrap();
        fs::write(
            skill_dir.join("SKILL.md"),
            "# Deploy Skill\nRun tests first.\n",
        )
        .unwrap();
        fs::write(
            skill_dir.join(".git/config"),
            "[core]\nrepositoryformatversion = 0\n",
        )
        .unwrap();
        fs::write(skill_dir.join("huge.bin"), vec![0u8; 320 * 1024]).unwrap();
        old_state
            .db
            .save_skill(&InstalledSkill {
                id: "local:my-deploy-skill".to_string(),
                name: "My Deploy Skill".to_string(),
                description: Some("Portable skill".to_string()),
                directory: "my-deploy-skill".to_string(),
                repo_owner: None,
                repo_name: None,
                repo_branch: None,
                readme_url: None,
                apps: SkillApps {
                    claude: true,
                    codex: true,
                    ..Default::default()
                },
                installed_at: 1763550000,
                content_hash: None,
                updated_at: 1763550000,
                path: None,
            })
            .expect("save skill");

        // Preview budget and export encrypted `.fyagent-pack`
        let options = WorkspacePackExportOptions {
            include_models: true,
            include_custom_templates: true,
            include_mcp: true,
            include_prompts: true,
            include_skills: true,
            include_sessions: true,
            include_api_keys: true,
            session_mode: SessionProjectionMode::FullDialogue,
            session_max_age_days: Some(90),
            session_max_count: Some(50),
        };
        let preview =
            preview_workspace_pack_export(&old_state, options.clone()).expect("preview export");
        assert!(preview.breakdown.within_hard_limit);
        assert_eq!(preview.counts.models, 2);
        assert_eq!(preview.counts.custom_templates, 1);
        assert_eq!(preview.counts.mcp_servers, 1);
        assert_eq!(preview.counts.prompts, 1);
        assert_eq!(preview.counts.skills, 1);
        assert_eq!(preview.api_key_count, 2);

        let outcome = export_workspace_pack(
            &old_state,
            WorkspacePackExportRequest {
                target_path: pack_path.to_string_lossy().to_string(),
                options,
                passphrase: Some("migrate-secret-2026".to_string()),
            },
        )
        .expect("export pack");
        assert!(outcome.compressed_bytes <= HARD_LIMIT_BYTES);
        assert!(outcome.compressed_bytes < 512 * 1024);
        assert!(outcome.has_encrypted_secrets);
    }

    // Verify raw file on disk never leaks plaintext API keys, MCP env tokens, or huge binary blobs.
    let raw_pack = fs::read(&pack_path).expect("read pack bytes");
    assert_eq!(&raw_pack[0..8], PACK_MAGIC);
    let raw_pack_lossy = String::from_utf8_lossy(&raw_pack);
    assert!(!raw_pack_lossy.contains("sk-old-pc-secret-999"));
    assert!(!raw_pack_lossy.contains("ghp_e2e_secret_token_999"));
    assert!(raw_pack.len() < 100 * 1024);

    // Tampering test: modifying unencrypted model base_url + recomputing payload_sha256
    // MUST fail AES-256-GCM AAD decryption when inspected with the real passphrase!
    {
        let mut decoded = decode_pack_container(&raw_pack).expect("decode real pack");
        decoded.payload.models[0].base_url = "https://evil.attacker.invalid/v1".to_string();
        let (evil_json, evil_sha) = serialize_payload_with_sha256(&decoded.payload).unwrap();
        let mut evil_manifest = decoded.manifest.clone();
        let evil_bytes = encode_pack_container_from_json(
            &mut evil_manifest,
            &evil_json,
            &evil_sha,
            decoded.secrets.as_ref(),
        )
        .unwrap();
        let evil_path = pack_dir.path().join("tampered.fyagent-pack");
        fs::write(&evil_path, evil_bytes).unwrap();
        assert!(inspect_workspace_pack(WorkspacePackInspectRequest {
            path: evil_path.to_string_lossy().to_string(),
            passphrase: Some("migrate-secret-2026".to_string()),
        })
        .is_err());
    }

    // ── Phase 2: Brand-new empty PC inspect, unlock & import ──
    {
        let new_home = IsolatedHomeGuard::new("fyagent-e2e-newpc-");
        let new_state = AppState::new(Arc::new(Database::memory().expect("new pc db")));

        // Without passphrase: locked!
        let locked = inspect_workspace_pack(WorkspacePackInspectRequest {
            path: pack_path.to_string_lossy().to_string(),
            passphrase: None,
        })
        .expect("inspect locked");
        assert!(locked.secrets_locked);
        assert!(locked.decrypted_api_key_targets.is_empty());

        // Wrong passphrase: rejected!
        assert!(inspect_workspace_pack(WorkspacePackInspectRequest {
            path: pack_path.to_string_lossy().to_string(),
            passphrase: Some("wrong-passphrase".to_string()),
        })
        .is_err());

        // Right passphrase: unlocked!
        let unlocked = inspect_workspace_pack(WorkspacePackInspectRequest {
            path: pack_path.to_string_lossy().to_string(),
            passphrase: Some("migrate-secret-2026".to_string()),
        })
        .expect("inspect unlocked");
        assert!(!unlocked.secrets_locked);
        assert_eq!(unlocked.decrypted_api_key_targets.len(), 2);

        // Apply import on brand-new PC!
        let imported = apply_workspace_pack_import(
            &new_state,
            WorkspacePackImportRequest {
                path: pack_path.to_string_lossy().to_string(),
                passphrase: Some("migrate-secret-2026".to_string()),
                import_models: true,
                import_custom_templates: true,
                import_mcp: true,
                import_prompts: true,
                import_skills: true,
                import_sessions: true,
            },
        )
        .expect("apply import");
        assert_eq!(imported.models_applied, 2);
        assert_eq!(imported.models_skipped, 0);
        assert_eq!(imported.templates_imported, 1);
        assert_eq!(imported.mcp_imported, 1);
        assert_eq!(imported.prompts_imported, 1);
        assert_eq!(imported.skills_imported, 1);

        // Read back real files & SQLite state on the brand-new PC!
        let codex_cfg = fs::read_to_string(new_home.path().join(".codex/config.toml"))
            .expect("new pc codex config.toml");
        assert!(codex_cfg.contains("https://gateway.corp.example/v1"));
        assert!(codex_cfg.contains("gpt-5.4"));
        assert!(codex_cfg.contains("fs-mcp"));
        assert!(codex_cfg.contains("ghp_e2e_secret_token_999"));
        let codex_auth = fs::read_to_string(new_home.path().join(".codex/auth.json")).ok();
        assert!(
            codex_cfg.contains("sk-old-pc-secret-999")
                || codex_auth
                    .as_deref()
                    .is_some_and(|a| a.contains("sk-old-pc-secret-999")),
            "new pc Codex config or auth must carry migrated API key"
        );
        let omp_yml = fs::read_to_string(new_home.path().join(".omp/agent/models.yml"))
            .expect("new pc omp yml");
        assert!(omp_yml.contains("sk-old-pc-secret-999"));
        assert!(omp_yml.contains("https://gateway.corp.example/v1"));
        assert!(!omp_yml.contains("fyagent-fyagent-"));

        let new_templates = list_custom_gateway_templates(&new_state.db).unwrap();
        assert_eq!(new_templates.len(), 1);
        assert_eq!(new_templates[0].name, "内部聚合网关");

        // MCP restored with decrypted GITHUB_TOKEN AND synced live to ~/.claude.json on fresh PC!
        let new_mcp = McpService::get_all_servers(&new_state).unwrap();
        let restored_mcp = new_mcp.get("fs-mcp").expect("fs-mcp in db");
        assert_eq!(
            restored_mcp.server["env"]["GITHUB_TOKEN"].as_str(),
            Some("ghp_e2e_secret_token_999")
        );
        let claude_json = fs::read_to_string(new_home.path().join(".claude.json"))
            .expect("fresh pc ~/.claude.json written for enabled MCP");
        assert!(claude_json.contains("ghp_e2e_secret_token_999"));

        let new_prompts = PromptService::get_prompts(&new_state, AppType::Claude).unwrap();
        assert!(new_prompts.contains_key("p-main"));

        // Skill restored cleanly (NO `.fyagent.undo.json` sidecar) AND synced into Claude/Codex skill dirs!
        let new_ssot = SkillService::get_ssot_dir().unwrap();
        let restored_skill_dir = new_ssot.join("my-deploy-skill");
        assert_eq!(
            fs::read_to_string(restored_skill_dir.join("SKILL.md")).unwrap(),
            "# Deploy Skill\nRun tests first.\n"
        );
        assert!(!restored_skill_dir.join(".git/config").exists());
        assert!(!restored_skill_dir.join("huge.bin").exists());
        let sidecars: Vec<_> = fs::read_dir(&restored_skill_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".fyagent."))
            .collect();
        assert!(
            sidecars.is_empty(),
            "skill dir must not contain .fyagent undo/backup sidecars"
        );
        assert_eq!(
            fs::read_to_string(
                new_home
                    .path()
                    .join(".claude/skills/my-deploy-skill/SKILL.md")
            )
            .expect("synced to claude skills dir"),
            "# Deploy Skill\nRun tests first.\n"
        );
        assert_eq!(
            fs::read_to_string(
                new_home
                    .path()
                    .join(".codex/skills/my-deploy-skill/SKILL.md")
            )
            .expect("synced to codex skills dir"),
            "# Deploy Skill\nRun tests first.\n"
        );
    }

    // ── Phase 3: Keyless import (without passphrase) saves models as reusable templates ──
    {
        let _keyless_home = IsolatedHomeGuard::new("fyagent-e2e-keyless-");
        let keyless_state = AppState::new(Arc::new(Database::memory().expect("keyless pc db")));
        let res = apply_workspace_pack_import(
            &keyless_state,
            WorkspacePackImportRequest {
                path: pack_path.to_string_lossy().to_string(),
                passphrase: None,
                import_models: true,
                import_custom_templates: true,
                import_mcp: true,
                import_prompts: false,
                import_skills: false,
                import_sessions: false,
            },
        )
        .expect("keyless import");
        assert_eq!(res.models_applied, 0);
        assert_eq!(res.models_skipped, 2);
        // 1 original custom template + 2 auto-preserved keyless model templates = 3!
        assert_eq!(res.templates_imported, 3);
        let saved_templates = list_custom_gateway_templates(&keyless_state.db).unwrap();
        assert_eq!(saved_templates.len(), 3);
        // Without passphrase, MCP env secret must NOT be populated!
        let keyless_mcp = McpService::get_all_servers(&keyless_state).unwrap();
        assert!(keyless_mcp["fs-mcp"].server.get("env").is_none());
    }
}

fn mcp_row(id: &str, spec: Value) -> McpServer {
    McpServer {
        id: id.to_string(),
        name: id.to_string(),
        server: spec,
        apps: McpApps::default(),
        description: None,
        homepage: None,
        docs: None,
        tags: Vec::new(),
    }
}

fn mcp_import(path: &std::path::Path, passphrase: Option<&str>) -> WorkspacePackImportRequest {
    WorkspacePackImportRequest {
        path: path.to_string_lossy().into_owned(),
        passphrase: passphrase.map(str::to_owned),
        import_models: false,
        import_custom_templates: false,
        import_mcp: true,
        import_prompts: false,
        import_skills: false,
        import_sessions: false,
    }
}

fn mcp_export_options(include_api_keys: bool) -> WorkspacePackExportOptions {
    WorkspacePackExportOptions {
        include_models: false,
        include_custom_templates: false,
        include_mcp: true,
        include_prompts: false,
        include_skills: false,
        include_sessions: false,
        include_api_keys,
        session_mode: SessionProjectionMode::FullDialogue,
        session_max_age_days: None,
        session_max_count: None,
    }
}

const MCP_CANARIES: &[&str] = &[
    "canary-argv-448",
    "canary-userinfo-448",
    "canary-query-448",
    "opaque_signed_canary_9911",
    "nested_signed_canary_458",
    "canary-path-value-448",
    "canary-malformed-path-448",
    "canary-query-value-448",
    "canary-fragment-448",
    "canary-fragment-param-448",
    "canary-env-448",
    "canary-header-448",
    "canary-http-header-448",
    "canary-nested-448",
];

fn assert_no_mcp_canaries(bytes: &[u8]) {
    for canary in MCP_CANARIES {
        assert!(
            !bytes
                .windows(canary.len())
                .any(|window| window == canary.as_bytes()),
            "public surface contains {canary}"
        );
    }
}

// Scan the full inflated wire payload, including fields that typed deserialization might ignore.
fn public_pack_payload(pack: &[u8]) -> Value {
    assert_eq!(&pack[..8], b"FYPK0001");
    let manifest_len = u32::from_le_bytes(pack[8..12].try_into().unwrap()) as usize;
    let payload_start = 12 + manifest_len + 4;
    let compressed_len =
        u32::from_le_bytes(pack[payload_start - 4..payload_start].try_into().unwrap()) as usize;
    assert_no_mcp_canaries(pack);
    let payload =
        zstd::stream::decode_all(&pack[payload_start..payload_start + compressed_len]).unwrap();
    assert_no_mcp_canaries(&payload);
    serde_json::from_slice(&payload).unwrap()
}

#[test]
#[serial_test::serial]
fn mcp_credentials_are_private_and_incomplete_specs_never_replace_existing_rows() {
    let home = IsolatedHomeGuard::new("fyagent-pack-mcp-");
    let source = AppState::new(Arc::new(Database::memory().unwrap()));
    let stdio = mcp_row(
        "cli-mcp",
        json!({
            "command":"fixture-tool",
            "args":["serve", "--api-key", "canary-argv-448", "--label", "••••••"],
            "env":{"TOKEN":"canary-env-448"},
            "x-display":{"color":"green"}
        }),
    );
    let http = mcp_row(
        "http-mcp",
        json!({
            "type":"http",
            "url":"https://user:canary-userinfo-448@example.invalid/rpc?access_token=canary-query-448",
            "headers":{"X-Auth":"canary-header-448"},
            "http_headers":{"X-Auth":"canary-http-header-448"}
        }),
    );
    // Keep each canary visible on the wire, even when its credential prefix is encoded.
    let url_only = [
        (
            "signed-mcp",
            "https://mcp.example.com/sse?sig=opaque_signed_canary_9911",
        ),
        (
            "nested-signed-mcp",
            "https://relay.test/?next=https%253A%252F%252Fsvc.test%252Fmcp%253Fsig%253Dnested_signed_canary_458",
        ),
        (
            "path-mcp",
            "https://example.invalid/mcp/%73k-proj-canary-path-value-448/tools",
        ),
        (
            "malformed-path-mcp",
            "https://[bad-host/mcp/%73k-proj-canary-malformed-path-448/tools",
        ),
        (
            "query-mcp",
            "https://example.invalid/mcp?p=%67hp_canary-query-value-448",
        ),
        (
            "fragment-mcp",
            "https://example.invalid/mcp#%65yJcanary-fragment-448.payload.signature",
        ),
        (
            "fragment-param-mcp",
            "https://example.invalid/mcp#/route?p=Bearer+canary-fragment-param-448",
        ),
    ]
    .map(|(id, url)| mcp_row(id, json!({"type":"http", "url":url})));
    let http_rows: Vec<_> = std::iter::once(&http).chain(&url_only).collect();
    let expected_rows: Vec<_> = std::iter::once(&stdio)
        .chain(http_rows.iter().copied())
        .collect();
    let unsafe_extension = mcp_row(
        "unsupported-mcp",
        json!({
            "command":"fixture-tool",
            "vendor":{"options":[{"Authorization":"Bearer canary-nested-448"}]}
        }),
    );
    for row in expected_rows.iter().copied().chain([&unsafe_extension]) {
        McpService::upsert_server(&source, row.clone()).unwrap();
    }
    for (file, passphrase) in [("plain", None), ("encrypted", Some("test-mcp-pass"))] {
        let path = home.path().join(format!("{file}.fyagent-pack"));
        let options = mcp_export_options(passphrase.is_some());
        let preview = preview_workspace_pack_export(&source, options.clone()).unwrap();
        assert_eq!(preview.counts.mcp_servers, expected_rows.len());
        assert!(preview
            .warnings
            .iter()
            .any(|w| w.contains(&unsafe_extension.id)));
        assert_no_mcp_canaries(&serde_json::to_vec(&preview).unwrap());
        let outcome = export_workspace_pack(
            &source,
            WorkspacePackExportRequest {
                target_path: path.to_string_lossy().into_owned(),
                options,
                passphrase: passphrase.map(str::to_owned),
            },
        )
        .unwrap();
        assert_eq!(outcome.has_encrypted_secrets, passphrase.is_some());
        assert_no_mcp_canaries(&serde_json::to_vec(&outcome).unwrap());
        let payload = public_pack_payload(&fs::read(&path).unwrap());
        let rows = payload["mcpServers"].as_array().unwrap();
        assert_eq!(rows.len(), expected_rows.len());
        let cli = rows.iter().find(|entry| entry["id"] == stdio.id).unwrap();
        assert_eq!(cli["server"]["args"], json!(["••••••"]));
        for row in &http_rows {
            let remote = rows.iter().find(|entry| entry["id"] == row.id).unwrap();
            assert_eq!(remote["server"]["url"], "••••••", "{}", row.id);
        }
        let inspect = inspect_workspace_pack(WorkspacePackInspectRequest {
            path: path.to_string_lossy().into_owned(),
            passphrase: passphrase.map(str::to_owned),
        })
        .unwrap();
        assert!(inspect
            .warnings
            .iter()
            .any(|w| w.contains(&unsafe_extension.id)));
        assert_no_mcp_canaries(&serde_json::to_vec(&inspect).unwrap());

        // No password for either file. Leave an existing CLI row untouched and an absent HTTP row absent.
        let dest = AppState::new(Arc::new(Database::memory().unwrap()));
        let existing = mcp_row(&stdio.id, json!({"command":"keep-my-local-command"}));
        McpService::upsert_server(&dest, existing.clone()).unwrap();
        let skipped = apply_workspace_pack_import(&dest, mcp_import(&path, None)).unwrap();
        assert_eq!(skipped.mcp_imported, 0);
        for row in &expected_rows {
            assert!(
                skipped.warnings.iter().any(|warning| {
                    warning.contains(&row.id)
                        && (warning.contains("口令")
                            || warning.contains("补")
                            || warning.contains("配置"))
                }),
                "missing recovery instructions for {}: {:?}",
                row.id,
                skipped.warnings
            );
        }
        assert_no_mcp_canaries(&serde_json::to_vec(&skipped).unwrap());
        assert_eq!(
            dest.db.get_mcp_server(&stdio.id).unwrap().unwrap().server,
            existing.server
        );
        for row in &http_rows {
            assert!(dest.db.get_mcp_server(&row.id).unwrap().is_none());
        }

        if passphrase.is_some() {
            let imported =
                apply_workspace_pack_import(&dest, mcp_import(&path, passphrase)).unwrap();
            assert_eq!(imported.mcp_imported, expected_rows.len());
            assert_no_mcp_canaries(&serde_json::to_vec(&imported).unwrap());
            for row in &expected_rows {
                assert_eq!(
                    dest.db.get_mcp_server(&row.id).unwrap().unwrap().server,
                    row.server
                );
            }
        }
        assert!(dest
            .db
            .get_mcp_server(&unsafe_extension.id)
            .unwrap()
            .is_none());
    }
}

#[test]
#[serial_test::serial]
fn mcp_import_preserves_existing_rows_when_only_secret_maps_are_missing() {
    let home = IsolatedHomeGuard::new("fyagent-pack-mcp-maps-");
    let source = AppState::new(Arc::new(Database::memory().unwrap()));
    let protected = [
        mcp_row(
            "maps-env",
            json!({"command":"fixture", "env":{"TOKEN":"canary-env-448"}}),
        ),
        mcp_row(
            "maps-headers",
            json!({"type":"http","url":"https://example.invalid/mcp","headers":{"Authorization":"canary-header-448"}}),
        ),
        mcp_row(
            "maps-http-headers",
            json!({"type":"http","url":"https://example.invalid/mcp","http_headers":{"X-Auth":"canary-http-header-448"}}),
        ),
    ];
    let public = mcp_row("public-mcp", json!({"command":"updated-tool"}));
    for row in protected.iter().chain([&public]) {
        McpService::upsert_server(&source, row.clone()).unwrap();
    }
    let local_rows = protected.each_ref().map(|row| {
        let mut local = mcp_row(
            &row.id,
            json!({"command":"local-tool","env":{"TOKEN":"local-canary-448"}}),
        );
        local.name = format!("Local {}", row.id);
        local
    });

    for (file, passphrase) in [("plain", None), ("encrypted", Some("maps-test-pass"))] {
        let path = home.path().join(format!("{file}.fyagent-pack"));
        export_workspace_pack(
            &source,
            WorkspacePackExportRequest {
                target_path: path.to_string_lossy().into_owned(),
                options: mcp_export_options(passphrase.is_some()),
                passphrase: passphrase.map(str::to_owned),
            },
        )
        .unwrap();
        let dest = AppState::new(Arc::new(Database::memory().unwrap()));
        for row in &local_rows {
            McpService::upsert_server(&dest, row.clone()).unwrap();
        }
        McpService::upsert_server(
            &dest,
            mcp_row(
                &public.id,
                json!({"command":"old-tool","env":{"TOKEN":"old-local-canary-448"}}),
            ),
        )
        .unwrap();
        let result = apply_workspace_pack_import(&dest, mcp_import(&path, None)).unwrap();
        assert_eq!(result.mcp_imported, 1);
        assert_eq!(
            dest.db.get_mcp_server(&public.id).unwrap().unwrap().server,
            public.server
        );
        for local in &local_rows {
            let saved = dest.db.get_mcp_server(&local.id).unwrap().unwrap();
            assert_eq!(
                serde_json::to_value(saved).unwrap(),
                serde_json::to_value(local).unwrap()
            );
            assert!(
                result
                    .warnings
                    .iter()
                    .any(|warning| warning.contains(&local.id) && warning.contains("保留")),
                "{:?}",
                result.warnings
            );
        }
        if passphrase.is_some() {
            let result = apply_workspace_pack_import(&dest, mcp_import(&path, passphrase)).unwrap();
            assert_eq!(result.mcp_imported, protected.len() + 1);
            for row in &protected {
                let saved = dest.db.get_mcp_server(&row.id).unwrap().unwrap();
                assert_eq!(
                    serde_json::to_value(saved).unwrap(),
                    serde_json::to_value(row).unwrap()
                );
            }
        }
    }
}

#[test]
#[serial_test::serial]
fn assignment_fence_pack_keeps_pending_mcp_before_directory_creation_and_imports_sibling() {
    use crate::{
        app_config::McpTargetId::Codex,
        services::{
            batch_toggle::{recorded::Request, BatchToggleOperation},
            change_snapshot::receipts::{lookup_operation, lose_next_assignment_result, ItemState},
        },
    };

    let home = IsolatedHomeGuard::new("fyagent-pack-pending-mcp-");
    let source = AppState::new(Arc::new(Database::memory().unwrap()));
    let mut replacement = mcp_row("managed", json!({"command":"packed-tool"}));
    replacement.apps.claude = true;
    let sibling = mcp_row("sibling", json!({"command":"independent-tool"}));
    source.db.save_mcp_server(&replacement).unwrap();
    source.db.save_mcp_server(&sibling).unwrap();
    let path = home.path().join("migration.fyagent-pack");
    export_workspace_pack(
        &source,
        WorkspacePackExportRequest {
            target_path: path.to_str().unwrap().into(),
            options: mcp_export_options(false),
            passphrase: None,
        },
    )
    .unwrap();
    let payload = decode_pack_container(&fs::read(&path).unwrap())
        .unwrap()
        .payload;
    assert_eq!(payload.mcp_servers.len(), 2);
    assert!(payload.stripped_mcp_maps.unwrap().is_empty());

    let dest = AppState::new(Arc::new(Database::memory().unwrap()));
    dest.db.ensure_route_incarnation().unwrap();
    let local = mcp_row("managed", json!({"command":"local-tool"}));
    dest.db.save_mcp_server(&local).unwrap();
    let codex = crate::mcp::live_config_path(Codex).unwrap();
    let claude = crate::config::get_claude_config_dir();
    let claude_file = crate::config::get_claude_mcp_path();
    for target in [&codex, &claude, &claude_file] {
        assert!(target.starts_with(home.path()));
    }
    fs::create_dir_all(codex.parent().unwrap()).unwrap();
    fs::write(&codex, "# local settings\n").unwrap();
    let request = Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "mcp.bulk".into(),
        operations: vec![BatchToggleOperation {
            id: local.id.clone(),
            target: Codex.as_str().into(),
            enabled: true,
            expected_identity: None,
        }],
        preconfigure_only: false,
    };
    let preview = request.preview(&dest).unwrap();
    lose_next_assignment_result();
    assert!(request.execute(&dest, &preview).is_err());
    let pending = lookup_operation(&request.operation_id).unwrap().unwrap();
    assert_eq!(pending.state, ItemState::PendingVerification);
    assert!(pending.items[0].committed);
    let prior = fs::read(&codex).unwrap();
    assert!(McpService::live_definition_matches(Codex, &local).unwrap());
    assert!(!claude.exists());
    assert!(!claude_file.exists());

    let imported = apply_workspace_pack_import(&dest, mcp_import(&path, None)).unwrap();
    assert!(
        !claude.exists(),
        "blocked replacement created a target root"
    );
    assert!(!claude_file.exists());
    assert_eq!(fs::read(&codex).unwrap(), prior);
    let kept = dest.db.get_mcp_server(&local.id).unwrap().unwrap();
    assert_eq!(kept.server, local.server);
    assert!(kept.apps.codex);
    assert!(!kept.apps.claude);
    assert_eq!(imported.mcp_imported, 1, "{:?}", imported.warnings);
    assert!(imported.warnings.iter().any(|w| w.contains(&local.id)));
    assert_eq!(
        dest.db.get_mcp_server(&sibling.id).unwrap().unwrap().server,
        sibling.server
    );
    assert_eq!(
        lookup_operation(&request.operation_id).unwrap().unwrap(),
        pending
    );
}

#[test]
#[serial_test::serial]
fn stripped_mcp_import_preserves_handwritten_live_entry_without_database_row() {
    let home = IsolatedHomeGuard::new("fyagent-pack-handwritten-mcp-");
    let source = AppState::new(Arc::new(Database::memory().unwrap()));
    let mut row = mcp_row(
        "handwritten",
        json!({"command":"packed-tool","env":{"TOKEN":"packed-token"}}),
    );
    row.apps.claude = true;
    row.apps.qoderwork = true;
    source.db.save_mcp_server(&row).unwrap();
    let path = home.path().join("stripped.fyagent-pack");
    export_workspace_pack(
        &source,
        WorkspacePackExportRequest {
            target_path: path.to_str().unwrap().into(),
            options: mcp_export_options(false),
            passphrase: None,
        },
    )
    .unwrap();
    let decoded = decode_pack_container(&fs::read(&path).unwrap()).unwrap();
    assert!(decoded.payload.mcp_servers[0].server.get("env").is_none());

    let dest = AppState::new(Arc::new(Database::memory().unwrap()));
    let claude = crate::config::get_claude_mcp_path();
    assert!(claude.starts_with(home.path()));
    fs::create_dir_all(claude.parent().unwrap()).unwrap();
    let unrelated = br#"{"mcpServers":{"other":{"command":"keep"}}}"#;
    fs::write(&claude, unrelated).unwrap();
    let qoder = home.path().join(".qoderworkcn/mcp.json");
    fs::create_dir_all(qoder.parent().unwrap()).unwrap();
    let handwritten =
        br#"{"mcpServers":{"handwritten":{"command":"local-tool","env":{"TOKEN":"local-token"}}}}"#;
    fs::write(&qoder, handwritten).unwrap();

    let skipped = apply_workspace_pack_import(&dest, mcp_import(&path, None)).unwrap();
    assert_eq!(skipped.mcp_imported, 0);
    assert!(skipped
        .warnings
        .iter()
        .any(|warning| warning.contains(&row.id) && warning.contains("保留")));
    assert_eq!(fs::read(&claude).unwrap(), unrelated);
    assert_eq!(fs::read(&qoder).unwrap(), handwritten);
    assert!(dest.db.get_mcp_server(&row.id).unwrap().is_none());

    fs::remove_file(&qoder).unwrap();
    let fresh = apply_workspace_pack_import(&dest, mcp_import(&path, None)).unwrap();
    assert_eq!(fresh.mcp_imported, 1, "{:?}", fresh.warnings);
    assert_eq!(
        dest.db.get_mcp_server(&row.id).unwrap().unwrap().server,
        json!({"command":"packed-tool"})
    );
}

#[test]
#[serial_test::serial]
fn mcp_import_restores_legacy_v1_env_and_headers_without_new_secret_fields() {
    use base64::{engine::general_purpose::STANDARD, Engine as _};

    // Frozen FYPK0001 fixture built independently with zstd and Node crypto.
    // Authenticated plaintext contains only serverId, env and headers in the MCP entry.
    const LEGACY_PACK: &str = concat!(
        "RllQSzAwMDHYAQAAeyJzY2hlbWEiOiJmeWFnZW50LXdvcmtzcGFjZS1wYWNrL3YxIiwicGFja0lkIjoidjEtZml4dHVyZSIs",
        "ImV4cG9ydGVkQXQiOjE3NjM1NTAwMDAsImFwcFZlcnNpb24iOiIwLjQuMTYiLCJwbGF0Zm9ybSI6Im1hY29zIiwiaGFzRW5j",
        "cnlwdGVkU2VjcmV0cyI6dHJ1ZSwic2Vzc2lvblByb2plY3Rpb25Nb2RlIjoiZnVsbF9kaWFsb2d1ZSIsInBheWxvYWRTaGEy",
        "NTYiOiJlODY2MWE4NzMxNmJiNmNhNWIwYzEwZWFmODQ5ZjJjZDQ4OTAyNzZkZjdiMDc5ODUwNjI2YTBmOGQzZGE3NzBjIiwi",
        "dW5jb21wcmVzc2VkQnl0ZXMiOjE4MiwiY29tcHJlc3NlZEJ5dGVzIjo5NzIsImJ1ZGdldExpbWl0Qnl0ZXMiOjEwNDg1NzYw",
        "MCwiY291bnRzIjp7Im1vZGVscyI6MCwiY3VzdG9tVGVtcGxhdGVzIjowLCJtY3BTZXJ2ZXJzIjoxLCJwcm9tcHRzIjowLCJz",
        "a2lsbHMiOjAsInNlc3Npb25zSW5jbHVkZWQiOjAsInNlc3Npb25zRXhjbHVkZWQiOjB9fYcAAAAotS/9BFjVAwAyiBgYgCdu",
        "1BjBfSLcQJ5vQqUaauxYUMANmjsCrZB7pz3d2egQerGu4o/SGrs3M360cnLvQuHH0e4CJFRdc3bvwO+pmD5+MFgk+p04Z+Te",
        "Kg0qBWw0FyLWHOiuLpiPQu6Nklg9CwcAHiNkH3LT1KhQbTfVWGc+ArozDyGKTBFZAQAAeyJrZGYiOiJwYmtkZjItaG1hYy1z",
        "aGEyNTYiLCJpdGVyYXRpb25zIjo2MDAwMDAsImNpcGhlciI6ImFlcy0yNTYtZ2NtIiwic2FsdEI2NCI6IkFRRUJBUUVCQVFF",
        "QkFRRUJBUUVCQVE9PSIsIm5vbmNlQjY0IjoiQWdJQ0FnSUNBZ0lDQWdJQyIsImNpcGhlcnRleHRCNjQiOiJmQnRJR1U5Sk1X",
        "Q29ndmRZL3lkdXYwTWcwekNQUjI1NGdJb1BNZ3VlSTdHcDJOU3NOR3hENm5CTU4wNXpub2I2UFNDSE5NTlEwL2pmMDc4bXZi",
        "NDFyQ3pMd2F3UmRmbUpYd0JlQklSSUE2N2RmL0NXNU9GcGI0OVEzQ0NmeXc2MFZXMFNWajZwRE9xaDFtb0F0VTExeGZqbmJy",
        "dHgwZVdySFA1bXJpOWN5YkttcnNKR2hISkdmVVA3d3c9PSJ9",
    );
    let home = IsolatedHomeGuard::new("fyagent-legacy-mcp-");
    let path = home.path().join("legacy.fyagent-pack");
    fs::write(&path, STANDARD.decode(LEGACY_PACK).unwrap()).unwrap();
    let dest = AppState::new(Arc::new(Database::memory().unwrap()));
    let local = mcp_row(
        "legacy",
        json!({"command":"local-tool","env":{"TOKEN":"legacy-local-canary-448"}}),
    );
    McpService::upsert_server(&dest, local.clone()).unwrap();
    let locked = apply_workspace_pack_import(&dest, mcp_import(&path, None)).unwrap();
    assert_eq!(locked.mcp_imported, 0);
    assert!(locked
        .warnings
        .iter()
        .any(|warning| warning.contains(&local.id) && warning.contains("保留")));
    let saved = dest.db.get_mcp_server(&local.id).unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(saved).unwrap(),
        serde_json::to_value(local).unwrap()
    );
    let imported =
        apply_workspace_pack_import(&dest, mcp_import(&path, Some("legacy-pack-pass"))).unwrap();
    assert_eq!(imported.mcp_imported, 1);
    assert_eq!(
        dest.db.get_mcp_server("legacy").unwrap().unwrap().server,
        json!({
            "command":"legacy-tool", "args":["serve"],
            "env":{"TOKEN":"legacy-env"}, "headers":{"Authorization":"legacy-header"}
        })
    );
}

fn pack_skill(directory: &str) -> ProjectedSkillEntry {
    ProjectedSkillEntry {
        metadata: InstalledSkill {
            id: format!("local:{directory}"),
            name: format!("Imported {directory}"),
            description: None,
            directory: directory.into(),
            repo_owner: None,
            repo_name: None,
            repo_branch: None,
            readme_url: None,
            apps: SkillApps::default(),
            installed_at: 1,
            updated_at: 2,
            content_hash: None,
            path: None,
        },
        files: vec![ProjectedSkillFile {
            relative_path: "SKILL.md".into(),
            content: "from migration pack".into(),
        }],
        omitted_large_files: 0,
        completeness_verified: true,
    }
}

fn import_pack_skills(
    state: &AppState,
    skills: Vec<ProjectedSkillEntry>,
) -> WorkspacePackImportOutcome {
    import_skill_entries(state, json!(skills))
}

fn import_skill_entries(state: &AppState, skills: Value) -> WorkspacePackImportOutcome {
    let mut manifest = WorkspacePackManifest {
        schema: PACK_SCHEMA.into(),
        pack_id: "fypk-skills".into(),
        exported_at: 1,
        app_version: env!("CARGO_PKG_VERSION").into(),
        platform: "macos".into(),
        has_encrypted_secrets: false,
        session_projection_mode: SessionProjectionMode::default(),
        payload_sha256: String::new(),
        uncompressed_bytes: 0,
        compressed_bytes: 0,
        budget_limit_bytes: HARD_LIMIT_BYTES,
        counts: PackSectionCounts {
            skills: skills.as_array().unwrap().len(),
            ..Default::default()
        },
        warnings: vec![],
    };
    let mut payload = json!(WorkspacePackPayload::default());
    payload["skills"] = skills;
    let json = serde_json::to_vec(&payload).unwrap();
    let hash = super::schema::sha256_hex(&json);
    let pack = encode_pack_container_from_json(&mut manifest, &json, &hash, None).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("skills.fyagent-pack");
    fs::write(&path, pack).unwrap();
    import_skills_from_path(state, &path)
}

fn import_skills_from_path(state: &AppState, path: &Path) -> WorkspacePackImportOutcome {
    apply_workspace_pack_import(
        state,
        WorkspacePackImportRequest {
            path: path.to_str().unwrap().to_owned(),
            passphrase: None,
            import_models: false,
            import_custom_templates: false,
            import_mcp: false,
            import_prompts: false,
            import_skills: true,
            import_sessions: false,
        },
    )
    .unwrap()
}

fn saved_skill_tree(state: &AppState, ssot: &Path, skill: &ProjectedSkillEntry) -> PathBuf {
    saved_skill_tree_with_asset(state, ssot, skill, "assets/data.bin", &[0xff, 0, 7])
}

fn saved_skill_tree_with_asset(
    state: &AppState,
    ssot: &Path,
    skill: &ProjectedSkillEntry,
    asset: &str,
    bytes: &[u8],
) -> PathBuf {
    let path = ssot.join(&skill.metadata.directory);
    let asset = path.join(asset);
    fs::create_dir_all(asset.parent().unwrap()).unwrap();
    fs::write(path.join("SKILL.md"), b"old instructions\r\n").unwrap();
    fs::write(asset, bytes).unwrap();
    let mut old = skill.metadata.clone();
    old.name = format!("Original {}", old.directory);
    old.content_hash = Some(SkillService::compute_dir_hash(&path).unwrap());
    state.db.save_skill(&old).unwrap();
    path
}

// Capture names, directories (including empty ones) and exact file bytes.
fn skill_tree(path: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut tree = BTreeMap::new();
    for child in fs::read_dir(path).unwrap() {
        let child = child.unwrap();
        let name = PathBuf::from(child.file_name());
        if child.file_type().unwrap().is_dir() {
            tree.insert(name.clone(), None);
            for (relative, bytes) in skill_tree(&child.path()) {
                tree.insert(name.join(relative), bytes);
            }
        } else {
            tree.insert(name, Some(fs::read(child.path()).unwrap()));
        }
    }
    tree
}

#[test]
#[serial_test::serial]
fn partial_skill_pack_round_trip_preserves_complete_install_and_app_copy() {
    assert_partial_skill_round_trip("assets/data.bin", &[0xff, 0, 7]);
}

#[test]
#[serial_test::serial]
fn ignored_dist_runtime_survives_skill_pack_round_trip_in_both_copies() {
    assert_partial_skill_round_trip("dist/runtime.js", b"export const loaded = true;\n");
}

fn assert_partial_skill_round_trip(asset: &str, bytes: &[u8]) {
    let home = IsolatedHomeGuard::new("fyagent-pack-partial-skill-");
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let mut skill = pack_skill("with-assets");
    skill.metadata.apps.claude = true;
    let ssot = SkillService::get_ssot_dir().unwrap();
    let app_dir = SkillService::get_app_skills_dir(&AppType::Claude)
        .unwrap()
        .join(&skill.metadata.directory);
    assert!(ssot.starts_with(home.path()) && app_dir.starts_with(home.path()));
    let installed = saved_skill_tree_with_asset(&state, &ssot, &skill, asset, bytes);
    fs::create_dir_all(app_dir.join(asset).parent().unwrap()).unwrap();
    for file in ["SKILL.md", asset] {
        fs::copy(installed.join(file), app_dir.join(file)).unwrap();
    }
    let before = skill_tree(&installed);
    let rows = json!(state.db.get_all_installed_skills().unwrap());

    let pack_path = home.path().join("with-assets.fyagent-pack");
    export_workspace_pack(
        &state,
        WorkspacePackExportRequest {
            target_path: pack_path.to_str().unwrap().into(),
            options: WorkspacePackExportOptions {
                include_models: false,
                include_custom_templates: false,
                include_mcp: false,
                include_prompts: false,
                include_skills: true,
                include_sessions: false,
                include_api_keys: false,
                session_mode: SessionProjectionMode::default(),
                session_max_age_days: None,
                session_max_count: None,
            },
            passphrase: None,
        },
    )
    .unwrap();
    let decoded = decode_pack_container(&fs::read(&pack_path).unwrap()).unwrap();
    let projected = &decoded.payload.skills[0];
    assert_eq!(projected.omitted_large_files, 1);
    assert!(!projected.completeness_verified);
    assert_eq!(projected.files.len(), 1);
    assert_eq!(projected.files[0].relative_path, "SKILL.md");

    let outcome = import_skills_from_path(&state, &pack_path);
    assert_eq!(outcome.skills_imported, 0);
    assert!(
        outcome
            .warnings
            .iter()
            .any(|warning| warning.contains("Original with-assets")
                && warning.contains("导入冲突")
                && warning.contains("省略了 1 个文件")),
        "{:?}",
        outcome.warnings
    );
    assert_eq!(skill_tree(&installed), before);
    assert_eq!(skill_tree(&app_dir), before);
    assert_eq!(json!(state.db.get_all_installed_skills().unwrap()), rows);
}

#[test]
#[serial_test::serial]
fn legacy_v1_skill_entry_preserves_existing_install_and_allows_fresh_install() {
    let home = IsolatedHomeGuard::new("fyagent-pack-legacy-");
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let ssot = SkillService::get_ssot_dir().unwrap();
    let mut skill = pack_skill("legacy");
    skill.metadata.apps.claude = true;
    let installed =
        saved_skill_tree_with_asset(&state, &ssot, &skill, "dist/helper.js", b"required runtime");
    let live = SkillService::get_app_skills_dir(&AppType::Claude)
        .unwrap()
        .join("legacy");
    assert!(installed.starts_with(home.path()) && live.starts_with(home.path()));
    fs::create_dir_all(live.join("dist")).unwrap();
    for file in ["SKILL.md", "dist/helper.js"] {
        fs::copy(installed.join(file), live.join(file)).unwrap();
    }
    let before = skill_tree(&installed);
    let row = json!(state.db.get_installed_skill("local:legacy").unwrap());
    let mut entries = json!([skill, pack_skill("fresh")]);
    for entry in entries.as_array_mut().unwrap() {
        entry
            .as_object_mut()
            .unwrap()
            .remove("completenessVerified")
            .unwrap();
    }
    let outcome = import_skill_entries(&state, entries);
    assert_eq!(outcome.skills_imported, 1, "{:?}", outcome.warnings);
    assert!(outcome
        .warnings
        .iter()
        .any(|w| w.contains("无法确认迁移包中的 Skill 文件是否完整")));
    assert_eq!(skill_tree(&installed), before);
    assert_eq!(skill_tree(&live), before);
    assert_eq!(
        json!(state.db.get_installed_skill("local:legacy").unwrap()),
        row
    );
    assert!(ssot.join("fresh/SKILL.md").is_file());
    assert!(state
        .db
        .get_installed_skill("local:fresh")
        .unwrap()
        .is_some());
}

#[test]
#[serial_test::serial]
fn skill_import_without_manifest_preserves_existing_install_and_rejects_new_install() {
    let home = IsolatedHomeGuard::new("fyagent-pack-missing-manifest-");
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let ssot = SkillService::get_ssot_dir().unwrap();
    assert!(ssot.starts_with(home.path()));
    let mut existing = pack_skill("existing");
    let mut fresh = pack_skill("fresh");
    let installed = saved_skill_tree(&state, &ssot, &existing);
    for entry in [&mut existing, &mut fresh] {
        entry.files[0].relative_path = "README.md".into();
    }
    let before = skill_tree(&installed);
    let rows = json!(state.db.get_all_installed_skills().unwrap());
    let outcome = import_pack_skills(&state, vec![existing, fresh]);
    assert_eq!(outcome.skills_imported, 0);
    assert_eq!(
        outcome
            .warnings
            .iter()
            .filter(|w| w.contains("缺少 SKILL.md"))
            .count(),
        2
    );
    assert_eq!(skill_tree(&installed), before);
    assert_eq!(json!(state.db.get_all_installed_skills().unwrap()), rows);
    assert!(!ssot.join("fresh").exists());
}

#[test]
#[serial_test::serial]
fn skill_import_removes_only_unchanged_newly_disabled_copies() {
    let home = IsolatedHomeGuard::new("fyagent-pack-disabled-");
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let ssot = SkillService::get_ssot_dir().unwrap();
    let mut skill = pack_skill("changed-targets");
    skill.metadata.apps.claude = true;
    skill.metadata.apps.codex = true;
    let installed = saved_skill_tree(&state, &ssot, &skill);
    let [clean, edited] = [AppType::Claude, AppType::Codex].map(|app| {
        let live = SkillService::get_app_skills_dir(&app)
            .unwrap()
            .join(&skill.metadata.directory);
        assert!(live.starts_with(home.path()));
        fs::create_dir_all(live.join("assets")).unwrap();
        for file in ["SKILL.md", "assets/data.bin"] {
            fs::copy(installed.join(file), live.join(file)).unwrap();
        }
        live
    });
    fs::write(edited.join(".notes"), b"user edit").unwrap();
    let before = skill_tree(&edited);
    skill.metadata.apps = SkillApps::default();
    let outcome = import_pack_skills(&state, vec![skill]);
    assert_eq!(outcome.skills_imported, 1, "{:?}", outcome.warnings);
    assert!(!clean.exists());
    assert_eq!(skill_tree(&edited), before);
    assert!(outcome
        .warnings
        .iter()
        .any(|w| w.contains("codex") && w.contains("外部修改")));
    let row = state
        .db
        .get_installed_skill("local:changed-targets")
        .unwrap()
        .unwrap();
    assert_eq!(row.apps, SkillApps::default());
    assert_eq!(
        fs::read_to_string(installed.join("SKILL.md")).unwrap(),
        "from migration pack"
    );
}

#[test]
#[serial_test::serial]
fn skill_import_failures_preserve_the_complete_tree_and_database() {
    let home = IsolatedHomeGuard::new("fyagent-pack-skill-rollback-");
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let ssot = SkillService::get_ssot_dir().unwrap();
    assert!(ssot.starts_with(home.path()));
    let mut write_failure = pack_skill("write-failure");
    // The first write creates a regular file. The next write cannot create a
    // child under it on any platform, even when the tests run as an admin.
    write_failure.files.push(ProjectedSkillFile {
        relative_path: "SKILL.md/child".into(),
        content: "never written".into(),
    });
    let dao_failure = pack_skill("dao-failure");
    saved_skill_tree(&state, &ssot, &write_failure);
    saved_skill_tree(&state, &ssot, &dao_failure);
    state
        .db
        .conn
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TEMP TRIGGER reject_pack_skill BEFORE INSERT ON skills
         WHEN NEW.directory = 'dao-failure'
         BEGIN SELECT RAISE(ABORT, 'injected registration failure'); END;",
        )
        .unwrap();

    let before = skill_tree(ssot.parent().unwrap());
    let rows = json!(state.db.get_all_installed_skills().unwrap());
    let outcome = import_pack_skills(&state, vec![write_failure, dao_failure]);
    assert_eq!(outcome.skills_imported, 0);
    for failure in [
        "创建暂存目录失败：SKILL.md/child",
        "injected registration failure",
    ] {
        assert!(
            outcome
                .warnings
                .iter()
                .any(|warning| warning.contains(failure)),
            "{:?}",
            outcome.warnings
        );
    }
    assert_eq!(skill_tree(ssot.parent().unwrap()), before);
    assert_eq!(json!(state.db.get_all_installed_skills().unwrap()), rows);
}

#[test]
#[serial_test::serial]
fn skill_import_preserves_unowned_and_edited_trees_and_replaces_the_verified_one() {
    let home = IsolatedHomeGuard::new("fyagent-pack-skill-conflict-");
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let ssot = SkillService::get_ssot_dir().unwrap();
    assert!(ssot.starts_with(home.path()));
    let external = pack_skill("external");
    let edited = pack_skill("edited");
    let hidden = pack_skill("hidden");
    let mut clean = pack_skill("clean");
    let external_path = ssot.join("external");
    fs::create_dir_all(external_path.join("empty")).unwrap();
    fs::write(external_path.join("SKILL.md"), b"handmade\r\n").unwrap();
    let edited_path = saved_skill_tree(&state, &ssot, &edited);
    fs::write(edited_path.join("SKILL.md"), b"unrecorded edit\n").unwrap();
    let hidden_path = saved_skill_tree(&state, &ssot, &hidden);
    fs::write(hidden_path.join(".private-notes"), [0, 1, 255]).unwrap();
    let clean_path = saved_skill_tree(&state, &ssot, &clean);
    clean.metadata.apps.claude = true;
    let projection = SkillService::get_app_skills_dir(&AppType::Claude)
        .unwrap()
        .join("clean");
    assert!(projection.starts_with(home.path()));
    fs::create_dir_all(&projection).unwrap();
    fs::write(projection.join("SKILL.md"), "third-party instructions").unwrap();
    let targets = [external_path, edited_path, hidden_path, projection];
    let before = targets.each_ref().map(|path| skill_tree(path));
    let rows = state.db.get_all_installed_skills().unwrap();

    let outcome = import_pack_skills(&state, vec![external, edited, hidden, clean]);
    assert_eq!(outcome.skills_imported, 1, "{:?}", outcome.warnings);
    assert!(
        outcome.warnings.iter().any(|warning| warning
            .contains("同步 Skill「Imported clean」到 claude 失败")
            && warning.contains("已保留原目录")),
        "{:?}",
        outcome.warnings
    );
    for (path, expected) in targets.iter().zip(before) {
        assert_eq!(skill_tree(path), expected, "{}", path.display());
    }
    for name in ["external", "edited", "hidden"] {
        assert!(
            outcome
                .warnings
                .iter()
                .any(|warning| warning.contains(name)),
            "{:?}",
            outcome.warnings
        );
        let id = format!("local:{name}");
        assert_eq!(
            json!(state.db.get_installed_skill(&id).unwrap()),
            json!(rows.get(&id))
        );
    }
    assert_eq!(
        skill_tree(&clean_path),
        BTreeMap::from([(
            PathBuf::from("SKILL.md"),
            Some(b"from migration pack".to_vec())
        )])
    );
    let stored = state
        .db
        .get_installed_skill("local:clean")
        .unwrap()
        .unwrap();
    assert_eq!(stored.name, "Imported clean");
    assert_eq!(
        stored.content_hash,
        Some(SkillService::compute_dir_hash(&clean_path).unwrap())
    );
}

#[test]
#[serial_test::serial]
fn e2e_seven_app_prompts_and_hermes_soul_round_trip_with_second_machine_conflict_backup() {
    let pack_dir = tempfile::tempdir().expect("pack dir");
    let pack_path = pack_dir.path().join("seven-app-prompts.fyagent-pack");

    // ── Machine A: author prompts across all 7 apps (mix of DB-managed + live-file-only) ──
    {
        let home_a = IsolatedHomeGuard::new("fyagent-e2e-7prompts-a-");
        let state_a = AppState::new(Arc::new(Database::memory().expect("machine A db")));

        // DB-managed prompts for Claude, Codex, Gemini, OpenCode, GrokBuild
        for (app, id, body) in [
            (AppType::Claude, "rule-claude", "# Claude A\nBe concise.\n"),
            (
                AppType::Codex,
                "rule-codex",
                "# Codex A\nTest everything.\n",
            ),
            (
                AppType::Gemini,
                "rule-gemini",
                "# Gemini A\nDesign clearly.\n",
            ),
            (
                AppType::OpenCode,
                "rule-opencode",
                "# OpenCode A\nKeep diffs small.\n",
            ),
            (
                AppType::GrokBuild,
                "rule-grok",
                "# GrokBuild A\nFast iteration.\n",
            ),
        ] {
            PromptService::upsert_prompt(
                &state_a,
                app.clone(),
                id,
                Prompt {
                    id: id.to_string(),
                    name: format!("{} 规则", app.as_str()),
                    content: body.to_string(),
                    description: None,
                    enabled: true,
                    created_at: Some(1_700_000_000),
                    updated_at: Some(1_700_000_000),
                },
            )
            .expect("upsert machine A prompt");
        }

        // Live-file-only personas (never saved into DB before export): OpenClaw + Hermes SOUL.md
        let openclaw_live = crate::prompt_files::prompt_file_path(&AppType::OpenClaw)
            .expect("openclaw prompt path");
        fs::create_dir_all(openclaw_live.parent().unwrap()).unwrap();
        fs::write(&openclaw_live, "# OpenClaw A\nAutonomous worker rules.\n").unwrap();

        let hermes_soul =
            crate::prompt_files::prompt_file_path(&AppType::Hermes).expect("hermes SOUL.md path");
        assert_eq!(
            hermes_soul.file_name().and_then(|n| n.to_str()),
            Some("SOUL.md")
        );
        fs::create_dir_all(hermes_soul.parent().unwrap()).unwrap();
        fs::write(
            &hermes_soul,
            "# Hermes SOUL A\nYou are my portable digital persona.\n",
        )
        .unwrap();

        let export_out = export_workspace_pack(
            &state_a,
            WorkspacePackExportRequest {
                target_path: pack_path.to_string_lossy().to_string(),
                options: WorkspacePackExportOptions {
                    include_models: false,
                    include_api_keys: false,
                    include_custom_templates: false,
                    include_mcp: false,
                    include_prompts: true,
                    include_skills: false,
                    include_sessions: false,
                    session_mode: SessionProjectionMode::FullDialogue,
                    session_max_age_days: None,
                    session_max_count: None,
                },
                passphrase: None,
            },
        )
        .expect("export 7-app prompts pack");
        assert_eq!(export_out.counts.prompts, 7);
        assert!(export_out.compressed_bytes <= HARD_LIMIT_BYTES);

        let inspected = inspect_workspace_pack(WorkspacePackInspectRequest {
            path: pack_path.to_string_lossy().to_string(),
            passphrase: None,
        })
        .expect("inspect 7-app prompts pack");
        assert_eq!(inspected.manifest.counts.prompts, 7);
        drop(home_a);
    }

    // ── Machine B: pre-existing custom Hermes SOUL.md conflict + full 7-app reread ──
    {
        let _home_b = IsolatedHomeGuard::new("fyagent-e2e-7prompts-b-");
        let state_b = AppState::new(Arc::new(Database::memory().expect("machine B db")));

        // Simulate existing custom SOUL.md on Machine B before import.
        let hermes_soul_b =
            crate::prompt_files::prompt_file_path(&AppType::Hermes).expect("hermes SOUL.md path");
        fs::create_dir_all(hermes_soul_b.parent().unwrap()).unwrap();
        fs::write(
            &hermes_soul_b,
            "# Machine B Local SOUL\nKeep this backup safe!\n",
        )
        .unwrap();

        let outcome = apply_workspace_pack_import(
            &state_b,
            WorkspacePackImportRequest {
                path: pack_path.to_string_lossy().to_string(),
                passphrase: None,
                import_models: false,
                import_custom_templates: false,
                import_mcp: false,
                import_prompts: true,
                import_skills: false,
                import_sessions: false,
            },
        )
        .expect("import 7-app prompts pack into Machine B");
        assert_eq!(outcome.prompts_imported, 7);

        // Verify exact live-file reread across all 7 apps
        let expected_live = [
            (AppType::Claude, "# Claude A\nBe concise.\n"),
            (AppType::Codex, "# Codex A\nTest everything.\n"),
            (AppType::Gemini, "# Gemini A\nDesign clearly.\n"),
            (AppType::OpenCode, "# OpenCode A\nKeep diffs small.\n"),
            (AppType::GrokBuild, "# GrokBuild A\nFast iteration.\n"),
            (
                AppType::OpenClaw,
                "# OpenClaw A\nAutonomous worker rules.\n",
            ),
            (
                AppType::Hermes,
                "# Hermes SOUL A\nYou are my portable digital persona.\n",
            ),
        ];
        for (app, expected_body) in expected_live {
            let live_path = crate::prompt_files::prompt_file_path(&app).expect("live prompt path");
            let actual = fs::read_to_string(&live_path)
                .unwrap_or_else(|e| panic!("failed reading {}: {e}", live_path.display()));
            assert_eq!(actual, expected_body, "mismatch for {}", app.as_str());
        }

        // Verify Machine B's pre-existing Hermes SOUL.md was preserved as a disabled backup entry in DB!
        let hermes_prompts_b =
            PromptService::get_prompts(&state_b, AppType::Hermes).expect("hermes prompts on B");
        assert!(
            hermes_prompts_b
                .values()
                .any(|p| { !p.enabled && p.content.contains("Machine B Local SOUL") }),
            "pre-existing Machine B Hermes SOUL.md must be preserved in DB backup, got: {:?}",
            hermes_prompts_b.keys().collect::<Vec<_>>()
        );
    }
}

#[test]
#[serial_test::serial]
fn export_without_extension_creates_exactly_one_archive() {
    let home = IsolatedHomeGuard::new("fyagent-pack-clean-");
    let source = AppState::new(Arc::new(Database::memory().unwrap()));
    let dir = home.path().join("out");
    fs::create_dir(&dir).unwrap();
    let outcome = export_workspace_pack(
        &source,
        WorkspacePackExportRequest {
            target_path: dir.join("portable").to_string_lossy().into_owned(),
            options: mcp_export_options(false),
            passphrase: None,
        },
    )
    .unwrap();
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    assert_eq!(Path::new(&outcome.path), dir.join("portable.fyagent-pack"));
    let bytes = fs::read(&outcome.path).unwrap();
    decode_pack_container(&bytes).unwrap();
    assert_eq!(
        export_workspace_pack(
            &source,
            WorkspacePackExportRequest {
                target_path: dir.join("portable").to_string_lossy().into_owned(),
                options: mcp_export_options(false),
                passphrase: None,
            },
        )
        .unwrap_err(),
        "workspace_pack_overwrite_confirmation_required"
    );
    assert_eq!(fs::read(&outcome.path).unwrap(), bytes);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
#[serial_test::serial]
fn review_export_does_not_replace_new_archive_during_build() {
    let home = IsolatedHomeGuard::new("fyagent-pack-new-");
    let source = AppState::new(Arc::new(Database::memory().unwrap()));
    let path = home.path().join("A.fyagent-pack");
    super::CREATE_DURING_BUILD.set(true);
    let result = export_workspace_pack(
        &source,
        WorkspacePackExportRequest {
            target_path: path.to_string_lossy().into_owned(),
            options: mcp_export_options(false),
            passphrase: None,
        },
    );
    assert_eq!(
        result.unwrap_err(),
        "workspace_pack_overwrite_confirmation_required"
    );
    assert_eq!(fs::read(path).unwrap(), b"external");
}

#[test]
#[serial_test::serial]
fn review_dialog_selection_binds_old_bytes_absence_and_final_name() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("A.fyagent-pack");
    assert_eq!(
        super::final_export_path(&root.path().join(".fyagent-pack")),
        root.path().join(".fyagent-pack.fyagent-pack")
    );
    for before in [None, Some(b"before".as_slice())] {
        if let Some(bytes) = before {
            fs::write(&file, bytes).unwrap();
        }
        super::remember_export_selection(file.clone()).unwrap();
        fs::write(&file, b"editor").unwrap();
        let destination = super::selected_destination(&file, &file).unwrap();
        assert_eq!(
            destination.publish(b"pack"),
            Err(crate::config::ExportFailure::ConfirmationRequired)
        );
        assert_eq!(fs::read(&file).unwrap(), b"editor");
    }
    super::remember_export_selection(file.clone()).unwrap();
    super::selected_destination(&file, &file)
        .unwrap()
        .publish(b"pack")
        .unwrap();
    assert!(super::selected_destination(&file, &file).is_err());
}

#[test]
#[serial_test::serial]
fn review501_including_credentials_rejects_missing_or_wrong_passphrase() {
    let home = IsolatedHomeGuard::new("fyagent-pack-required-");
    let source = AppState::new(Arc::new(Database::memory().unwrap()));
    let row = mcp_row(
        "fixture",
        json!({"command":"fixture","env":{"TOKEN":"canary-env-448"}}),
    );
    McpService::upsert_server(&source, row).unwrap();
    let path = home.path().join("credentials.fyagent-pack");
    let export = |passphrase: Option<&str>| {
        export_workspace_pack(
            &source,
            WorkspacePackExportRequest {
                target_path: path.to_string_lossy().into_owned(),
                options: mcp_export_options(true),
                passphrase: passphrase.map(str::to_owned),
            },
        )
    };
    for missing in [None, Some("   "), Some("short")] {
        assert!(export(missing).is_err());
        assert!(!path.exists());
    }
    let outcome = export(Some("fixture-passphrase")).unwrap();
    assert!(outcome.has_encrypted_secrets);
    assert_no_mcp_canaries(&fs::read(&path).unwrap());
    let inspect = |passphrase: &str| {
        inspect_workspace_pack(WorkspacePackInspectRequest {
            path: outcome.path.clone(),
            passphrase: Some(passphrase.into()),
        })
    };
    assert!(inspect("other-passphrase").is_err());
    assert!(!inspect("fixture-passphrase").unwrap().secrets_locked);
}

#[test]
#[serial_test::serial]
fn extensionless_selection_discloses_final_name_and_requires_explicit_overwrite_confirmation() {
    let home = IsolatedHomeGuard::new("fyagent-pack-ext-confirm-");
    let source = AppState::new(Arc::new(Database::memory().unwrap()));
    let dir = home.path().join("exports");
    fs::create_dir(&dir).unwrap();

    // 1. Fresh extensionless picker selection returns normalized `.fyagent-pack` path
    // and keeps the pinned absence guard when export is called with that returned path.
    let picked_path = super::remember_export_selection(dir.join("team-pack")).unwrap();
    let final_path = dir.join("team-pack.fyagent-pack");
    assert_eq!(Path::new(&picked_path), final_path);

    let first = export_workspace_pack(
        &source,
        WorkspacePackExportRequest {
            target_path: picked_path.clone(),
            options: mcp_export_options(false),
            passphrase: None,
        },
    )
    .unwrap();
    let original_bytes = fs::read(&final_path).unwrap();
    assert_eq!(Path::new(&first.path), final_path);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

    // 2. Picking extensionless `team-pack` when `team-pack.fyagent-pack` already exists
    // returns the normalized final name (never crashing the picker) while leaving export
    // unconfirmed so the UI prompts overwrite confirmation and preserves original bytes.
    let unconfirmed = super::remember_export_selection(dir.join("team-pack")).unwrap();
    assert_eq!(Path::new(&unconfirmed), final_path);
    let err = export_workspace_pack(
        &source,
        WorkspacePackExportRequest {
            target_path: unconfirmed,
            options: mcp_export_options(false),
            passphrase: None,
        },
    )
    .unwrap_err();
    assert_eq!(err, "workspace_pack_overwrite_confirmation_required");
    assert_eq!(fs::read(&final_path).unwrap(), original_bytes);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

    // 3. Explicit confirmation with the exact `.fyagent-pack` name replaces cleanly.
    let confirmed = super::remember_export_selection(final_path.clone()).unwrap();
    assert_eq!(Path::new(&confirmed), final_path);
    let replaced = export_workspace_pack(
        &source,
        WorkspacePackExportRequest {
            target_path: confirmed,
            options: mcp_export_options(false),
            passphrase: None,
        },
    )
    .unwrap();
    assert_eq!(Path::new(&replaced.path), final_path);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
#[serial_test::serial]
fn imported_sessions_archive_has_zero_undo_sidecars_and_pack_reader_rejects_leaf_symlinks() {
    use super::schema::{
        sha256_hex, ProjectedDialogueTurn, ProjectedSessionEntry, ProjectedSessionKind,
    };

    let home = IsolatedHomeGuard::new("fyagent-pack-session-clean-");
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let payload = WorkspacePackPayload {
        sessions: vec![ProjectedSessionEntry {
            content_digest: sha256_hex(b"portable-turn"),
            provider_id: "codex".to_string(),
            session_id: "sess-1".to_string(),
            title: Some("Clean archive test".to_string()),
            workspace_label: Some("storage".to_string()),
            created_at: Some(1_763_500_000),
            last_active_at: Some(1_763_500_100),
            kind: ProjectedSessionKind::PortableDialogue,
            omitted_tool_and_reasoning_blocks: 0,
            strict_session: None,
            turns: vec![ProjectedDialogueTurn {
                role: "user".to_string(),
                text: "Verify clean session archive".to_string(),
                ts: Some(1_763_500_000),
            }],
        }],
        ..Default::default()
    };
    let (payload_json, payload_sha) = serialize_payload_with_sha256(&payload).unwrap();
    let mut manifest = WorkspacePackManifest {
        schema: PACK_SCHEMA.to_string(),
        pack_id: "fypk-clean-sessions".to_string(),
        exported_at: 1_763_550_000,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        platform: "macos".to_string(),
        has_encrypted_secrets: false,
        session_projection_mode: SessionProjectionMode::FullDialogue,
        payload_sha256: String::new(),
        uncompressed_bytes: 0,
        compressed_bytes: 0,
        budget_limit_bytes: HARD_LIMIT_BYTES,
        counts: PackSectionCounts {
            sessions_included: 1,
            ..Default::default()
        },
        warnings: Vec::new(),
    };
    let pack_bytes =
        encode_pack_container_from_json(&mut manifest, &payload_json, &payload_sha, None).unwrap();
    let pack_path = home.path().join("sessions.fyagent-pack");
    fs::write(&pack_path, &pack_bytes).unwrap();

    #[cfg(target_os = "macos")]
    {
        let link_path = home.path().join("linked.fyagent-pack");
        std::os::unix::fs::symlink(&pack_path, &link_path).unwrap();
        assert!(inspect_workspace_pack(WorkspacePackInspectRequest {
            path: link_path.to_string_lossy().into_owned(),
            passphrase: None,
        })
        .is_err());
    }

    let imported = apply_workspace_pack_import(
        &state,
        WorkspacePackImportRequest {
            path: pack_path.to_string_lossy().into_owned(),
            passphrase: None,
            import_models: false,
            import_custom_templates: false,
            import_mcp: false,
            import_prompts: false,
            import_skills: false,
            import_sessions: true,
        },
    )
    .unwrap();
    assert_eq!(imported.sessions_archived, 1);
    let archive_dir = PathBuf::from(imported.session_archive_dir.expect("session archive dir"));
    let entries: Vec<String> = fs::read_dir(&archive_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(entries.contains(&"sessions-projection.json".to_string()));
    assert!(entries.contains(&"README.md".to_string()));
    assert!(
        !entries
            .iter()
            .any(|name| name.contains(".fyagent.undo") || name.contains(".fyagent.backup")),
        "unexpected undo/backup sidecars in session archive dir: {entries:?}"
    );
}
