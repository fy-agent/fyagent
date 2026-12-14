use fyagent_lib::{McpImportCounts, McpTargetId};
use std::collections::HashMap;
use std::fs;

use serde_json::json;

use fyagent_lib::{
    get_claude_mcp_path, get_claude_mcp_status, get_claude_settings_path, get_codex_config_path,
    get_grok_config_path, import_default_config_test_hook, read_claude_mcp_config, update_settings,
    AppError, AppSettings, AppType, McpApps, McpServer, McpService, MultiAppConfig,
    ProviderService,
};

#[path = "support.rs"]
mod support;
use support::{
    create_test_state, create_test_state_with_config, ensure_test_home, reset_test_fs, test_mutex,
};

#[test]
fn implicit_remote_reimport_preserves_legacy_sse_and_hermes_transport_default() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let fixture = tempfile::tempdir().unwrap();
    let hermes_dir = fixture.path().join("hermes");
    let opencode_dir = fixture.path().join("opencode");
    fs::create_dir_all(&hermes_dir).unwrap();
    fs::create_dir_all(&opencode_dir).unwrap();
    update_settings(AppSettings {
        hermes_config_dir: Some(hermes_dir.to_string_lossy().into_owned()),
        opencode_config_dir: Some(opencode_dir.to_string_lossy().into_owned()),
        ..Default::default()
    })
    .unwrap();
    let hermes = hermes_dir.join("config.yaml");
    let opencode = opencode_dir.join("opencode.json");
    let url = "https://example.test/mcp";
    let state = create_test_state().unwrap();
    let legacy = McpServer {
        id: "legacy".into(),
        name: "Existing server".into(),
        server: json!({"type": "sse", "url": url}),
        apps: Default::default(),
        description: None,
        homepage: None,
        docs: None,
        tags: vec![],
    };
    state.db.save_mcp_server(&legacy).unwrap();
    // Both clients used to infer SSE from this same unmarked native remote.
    fs::write(
        &hermes,
        serde_yaml::to_string(&json!({"mcp_servers": {
            "legacy": {"url": url}, "fresh": {"url": url}
        }}))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        &opencode,
        serde_json::to_vec(&json!({"mcp": {
            "legacy": {"type":"remote", "url":url}, "fresh": {"type":"remote", "url":url}
        }}))
        .unwrap(),
    )
    .unwrap();
    let report =
        McpService::import_from_sources(&state, vec![McpTargetId::Hermes, McpTargetId::OpenCode])
            .unwrap();
    assert!(report
        .sources
        .iter()
        .all(|result| result.failure_code.is_none()));
    assert_eq!(report.projection_failed, 0);
    let rows = state.db.get_all_mcp_servers().unwrap();
    assert_eq!(rows["legacy"].server, legacy.server);
    assert!(rows["legacy"].apps.hermes && rows["legacy"].apps.opencode);
    assert_eq!(rows["fresh"].server["type"], "http");
    let projected: serde_json::Value = serde_yaml::from_slice(&fs::read(&hermes).unwrap()).unwrap();
    assert_eq!(projected["mcp_servers"]["legacy"]["url"], url);
    assert!(projected["mcp_servers"]["legacy"]
        .get("transport")
        .is_none());

    // Neither an explicit protocol nor a differing URL qualifies for the legacy match.
    for spec in [
        json!({"transport":"http","url":url}),
        json!({"url":"https://other.test/mcp"}),
    ] {
        fs::write(
            &hermes,
            serde_yaml::to_string(&json!({"mcp_servers":{"legacy":spec}})).unwrap(),
        )
        .unwrap();
        fs::write(
            &opencode,
            serde_json::to_vec(&json!({"mcp":{"legacy":spec}})).unwrap(),
        )
        .unwrap();
        let report = McpService::import_from_sources(
            &state,
            vec![McpTargetId::Hermes, McpTargetId::OpenCode],
        )
        .unwrap();
        assert!(report
            .sources
            .iter()
            .all(|result| result.failure_code == Some("source_failed")));
    }
}

#[test]
fn i05_qoder_import_reports_disablements_and_provenance_survives_database_reopen() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let home = ensure_test_home();
    let path = home.join(".qoderworkcn/mcp.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let source = json!({"mcpServers": {
        "existing": {"command":"echo", "args":["same"], "enabled":false},
        "new-disabled": {"command":"echo", "enabled":false},
        "new-enabled": {"command":"echo", "enabled":true},
        "new-default": {"command":"echo"}
    }});
    let original = serde_json::to_vec(&source).unwrap();
    fs::write(&path, &original).unwrap();
    let state = create_test_state().unwrap();
    let existing = McpServer {
        id: "existing".into(),
        name: "Preserved Name".into(),
        server: json!({"command":"echo", "args":["same"]}),
        apps: McpApps {
            claude: true,
            qoderwork: true,
            ..McpApps::default()
        },
        description: Some("preserved".into()),
        homepage: None,
        docs: None,
        tags: vec!["preserved".into()],
    };
    state.db.save_mcp_server(&existing).unwrap();
    let report = McpService::import_from_sources(&state, vec![McpTargetId::QoderWork]).unwrap();
    assert_eq!(report.sources[0].counts.added, 2);
    assert_eq!(report.sources[0].counts.assignment_changed, 1);
    assert_eq!(report.sources[0].counts.disabled_skipped, 1);
    assert!(report.sources[0].failure_code.is_none());
    let mut expected = existing.clone();
    expected.apps.qoderwork = false;
    let actual = state.db.get_all_mcp_servers().unwrap();
    assert_eq!(
        serde_json::to_value(&actual["existing"]).unwrap(),
        serde_json::to_value(&expected).unwrap()
    );
    assert!(!actual.contains_key("new-disabled"));
    assert!(actual["new-enabled"].apps.qoderwork && actual["new-default"].apps.qoderwork);
    assert_eq!(report.projection_failed, 0);
    assert!(report.projection_failures.is_empty());
    let projected: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert!(projected["mcpServers"].get("existing").is_none());
    assert_eq!(
        projected["mcpServers"]["new-enabled"],
        json!({"command":"echo"})
    );
    assert_eq!(
        projected["mcpServers"]["new-disabled"],
        source["mcpServers"]["new-disabled"]
    );
    let repeated = McpService::import_from_sources(&state, vec![McpTargetId::QoderWork]).unwrap();
    assert_eq!(repeated.sources[0].counts.added, 0);
    assert_eq!(repeated.sources[0].counts.assignment_changed, 0);
    assert_eq!(repeated.sources[0].counts.unchanged, 2);
    assert_eq!(repeated.sources[0].counts.disabled_skipped, 1);
    let before_reopen =
        serde_json::to_value(McpService::get_server_views(&state).unwrap()).unwrap();
    drop(state);
    let reopened = create_test_state().unwrap();
    let views = McpService::get_server_views(&reopened).unwrap();
    assert_eq!(serde_json::to_value(&views).unwrap(), before_reopen);
    assert_eq!(views["existing"].sources, vec![McpTargetId::QoderWork]);

    // Boolean control changes are allowed; all other row fields stay owned by
    // the existing catalogue record, and only Qoder's flag changes.
    let mut enabled_source = source.clone();
    enabled_source["mcpServers"]["existing"]["enabled"] = json!(true);
    fs::write(&path, serde_json::to_vec(&enabled_source).unwrap()).unwrap();
    let enabled = McpService::import_from_sources(&reopened, vec![McpTargetId::QoderWork]).unwrap();
    assert_eq!(enabled.sources[0].counts.added, 0);
    assert_eq!(enabled.sources[0].counts.assignment_changed, 1);
    let saved = reopened.db.get_all_mcp_servers().unwrap();
    assert_eq!(
        serde_json::to_value(&saved["existing"]).unwrap(),
        serde_json::to_value(&existing).unwrap()
    );
}

#[test]
fn i05_disabled_and_enabled_spec_conflicts_reject_the_complete_source_without_writes() {
    let _guard = test_mutex().lock().unwrap();
    for enabled in [false, true] {
        reset_test_fs();
        let home = ensure_test_home();
        let state = create_test_state().unwrap();
        let existing = McpServer {
            id: "z-conflict".into(),
            name: "Original".into(),
            server: json!({"command":"echo", "custom":"original"}),
            apps: McpApps {
                qoderwork: true,
                codex: true,
                ..McpApps::default()
            },
            description: None,
            homepage: None,
            docs: None,
            tags: vec![],
        };
        state.db.save_mcp_server(&existing).unwrap();
        let before = serde_json::to_value(McpService::get_server_views(&state).unwrap()).unwrap();
        let path = home.join(".qoderworkcn/mcp.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // Successful import now creates an adapter backup. Isolate this
        // zero-write assertion from backups left by other fixture tests.
        let backup = path.with_file_name("mcp.json.backup");
        if backup.exists() {
            fs::remove_file(&backup).unwrap();
        }
        let bytes = serde_json::to_vec(&json!({"mcpServers": {
            "a-valid-new": {"command":"echo"},
            "z-conflict": {"command":"echo", "custom":"changed", "enabled":enabled}
        }}))
        .unwrap();
        fs::write(&path, &bytes).unwrap();
        let report = McpService::import_from_sources(&state, vec![McpTargetId::QoderWork]).unwrap();
        assert_eq!(report.sources[0].failure_code, Some("source_failed"));
        assert_eq!(report.sources[0].counts, McpImportCounts::default());
        assert_eq!(report.projection_failed, 0);
        assert!(report.projection_failures.is_empty());
        assert_eq!(
            serde_json::to_value(McpService::get_server_views(&state).unwrap()).unwrap(),
            before
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(!path.with_file_name("mcp.json.backup").exists());
    }
}

#[test]
fn i05_projection_preserves_unmanaged_disabled_sibling_and_explicit_enable_remains_available() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let home = ensure_test_home();
    let state = create_test_state().unwrap();
    let path = home.join(".qoderworkcn/mcp.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let sibling = json!({"command":"echo", "enabled":false, "source":"external-owner",
        "env":{"TOKEN":"private-sentinel"}, "custom":{"nested":true}});
    fs::write(
        &path,
        serde_json::to_vec(&json!({"root":"keep", "mcpServers":{"external":sibling}})).unwrap(),
    )
    .unwrap();
    let managed = McpServer {
        id: "managed".into(),
        name: "Managed".into(),
        server: json!({"command":"echo", "enabled":false}),
        apps: McpApps::default(),
        description: None,
        homepage: None,
        docs: None,
        tags: vec![],
    };
    state.db.save_mcp_server(&managed).unwrap();
    for action in ["enable", "sync", "disable", "delete"] {
        match action {
            "enable" => {
                McpService::toggle_target(&state, "managed", McpTargetId::QoderWork, true).unwrap()
            }
            "sync" => McpService::sync_all_enabled(&state).unwrap(),
            "disable" => {
                McpService::toggle_target(&state, "managed", McpTargetId::QoderWork, false).unwrap()
            }
            _ => {
                McpService::delete_server(&state, "managed").unwrap();
            }
        }
        let live: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(live["mcpServers"]["external"], sibling);
        assert_eq!(live["root"], "keep");
        if action == "enable" || action == "sync" {
            assert_eq!(live["mcpServers"]["managed"], json!({"command":"echo"}));
        } else {
            assert!(live["mcpServers"].get("managed").is_none());
        }
    }
}

#[test]
fn i05_selected_source_reports_partial_failure_and_rejects_empty_or_duplicate_selection() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let home = ensure_test_home();
    let state = create_test_state().unwrap();
    let qoder = home.join(".qoderworkcn/mcp.json");
    fs::create_dir_all(qoder.parent().unwrap()).unwrap();
    let bytes = br#"{"mcpServers":{"valid":{"command":"echo","env":{"TOKEN":"source-secret"}}}}"#;
    fs::write(&qoder, bytes).unwrap();
    let codex = get_codex_config_path();
    fs::create_dir_all(codex.parent().unwrap()).unwrap();
    fs::write(&codex, "private-key = = invalid").unwrap();
    assert!(McpService::import_from_sources(&state, vec![]).is_err());
    assert!(McpService::import_from_sources(
        &state,
        vec![McpTargetId::QoderWork, McpTargetId::QoderWork]
    )
    .is_err());
    assert!(state.db.get_all_mcp_servers().unwrap().is_empty());
    let report =
        McpService::import_from_sources(&state, vec![McpTargetId::Codex, McpTargetId::QoderWork])
            .unwrap();
    assert_eq!(report.sources[0].failure_code, Some("source_failed"));
    assert_eq!(report.sources[1].counts.added, 1);
    let public = serde_json::to_string(&report).unwrap();
    let home_display = home.to_string_lossy();
    for private in ["source-secret", "private-key", home_display.as_ref()] {
        assert!(!public.contains(private));
    }
    assert_eq!(report.projection_failed, 0);
    assert!(report.projection_failures.is_empty());
    assert_eq!(fs::read(&codex).unwrap(), b"private-key = = invalid");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(&qoder).unwrap()).unwrap(),
        serde_json::from_slice::<serde_json::Value>(bytes).unwrap()
    );
}

#[test]
fn import_reports_each_failed_projection_without_erasing_accepted_sources() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let home = ensure_test_home();
    let state = create_test_state().unwrap();
    let qoder = home.join(".qoderworkcn/mcp.json");
    fs::create_dir_all(qoder.parent().unwrap()).unwrap();
    let original = br#"{"mcpServers":{"first":{"command":"echo"},"second":{"command":"echo","env":{"TOKEN":"private-sentinel"}}}}"#;
    fs::write(&qoder, original).unwrap();
    let backup = qoder.with_file_name("mcp.json.backup");
    if backup.is_file() {
        fs::remove_file(&backup).unwrap();
    }
    // A directory at the required backup file deterministically rejects writes
    // on every host, without relying on chmod or administrator permissions.
    fs::create_dir(&backup).unwrap();
    let codex = get_codex_config_path();
    fs::create_dir_all(codex.parent().unwrap()).unwrap();
    fs::write(&codex, "[mcp_servers.first]\ncommand = \"echo\"\n[mcp_servers.second]\ncommand = \"echo\"\n[mcp_servers.second.env]\nTOKEN = \"private-sentinel\"\n").unwrap();
    let report =
        McpService::import_from_sources(&state, vec![McpTargetId::QoderWork, McpTargetId::Codex])
            .unwrap();
    fs::remove_dir(&backup).unwrap();
    assert_eq!(report.sources[0].counts.added, 2);
    assert_eq!(report.sources[1].counts.assignment_changed, 2);
    assert!(report
        .sources
        .iter()
        .all(|source| source.failure_code.is_none()));
    assert_eq!(report.projection_failed, 2);
    assert_eq!(report.projection_failures.len(), 2);
    let mut ids = report
        .projection_failures
        .iter()
        .map(|failure| {
            assert_eq!(failure.target, McpTargetId::QoderWork);
            assert_eq!(failure.reason, "io_failed");
            failure.server_id.as_deref().unwrap()
        })
        .collect::<Vec<_>>();
    ids.sort_unstable();
    assert_eq!(ids, vec!["first", "second"]);
    assert_eq!(fs::read(&qoder).unwrap(), original);
    let durable = state.db.get_all_mcp_servers().unwrap();
    assert_eq!(durable.len(), 2);
    assert!(durable
        .values()
        .all(|server| server.apps.qoderwork && server.apps.codex));
    let live: toml::Value = toml::from_str(&fs::read_to_string(&codex).unwrap()).unwrap();
    assert_eq!(
        live["mcp_servers"]["first"]["command"].as_str(),
        Some("echo")
    );
    assert_eq!(
        live["mcp_servers"]["second"]["env"]["TOKEN"].as_str(),
        Some("private-sentinel")
    );
    let wire = serde_json::to_value(&report).unwrap();
    assert_eq!(wire["projectionFailed"], 2);
    assert_eq!(wire["projectionFailures"].as_array().unwrap().len(), 2);
    assert_eq!(wire["projectionFailures"][0]["target"], "qoderwork");
    assert_eq!(wire["projectionFailures"][0]["reason"], "io_failed");
    let public = wire.to_string();
    assert!(!public.contains("private-sentinel"));
    assert!(!public.contains(home.to_string_lossy().as_ref()));
}

#[test]
fn import_projection_continues_after_invalid_entry_and_claude_collection_failure() {
    let _guard = test_mutex().lock().unwrap();
    for target in [McpTargetId::QoderWork, McpTargetId::Claude] {
        reset_test_fs();
        let home = ensure_test_home();
        let state = create_test_state().unwrap();
        let bad = McpServer {
            id: "a-invalid".into(),
            name: "Legacy invalid row".into(),
            server: json!({"command":[], "env":{"TOKEN":"private-sentinel"}}),
            apps: McpApps {
                qoderwork: target == McpTargetId::QoderWork,
                claude: target == McpTargetId::Claude,
                ..McpApps::default()
            },
            description: None,
            homepage: None,
            docs: None,
            tags: vec![],
        };
        state.db.save_mcp_server(&bad).unwrap();
        let path = if target == McpTargetId::Claude {
            get_claude_mcp_path()
        } else {
            home.join(".qoderworkcn/mcp.json")
        };
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original =
            br#"{"mcpServers":{"z-valid":{"command":"echo","enabled":true}},"unrelated":"keep"}"#;
        fs::write(&path, original).unwrap();
        let codex = get_codex_config_path();
        fs::create_dir_all(codex.parent().unwrap()).unwrap();
        fs::write(&codex, "[mcp_servers.codex_good]\ncommand = \"echo\"\n").unwrap();
        let report =
            McpService::import_from_sources(&state, vec![target, McpTargetId::Codex]).unwrap();
        assert_eq!(report.sources[0].counts.added, 1);
        assert_eq!(report.sources[1].counts.added, 1);
        assert!(report
            .sources
            .iter()
            .all(|source| source.failure_code.is_none()));
        assert_eq!(report.projection_failed, 1);
        assert_eq!(report.projection_failures.len(), 1);
        let failure = &report.projection_failures[0];
        assert_eq!(failure.target, target);
        assert_eq!(failure.reason, "invalid_config");
        if target == McpTargetId::Claude {
            assert!(failure.server_id.is_none());
            assert_eq!(fs::read(&path).unwrap(), original);
        } else {
            assert_eq!(failure.server_id.as_deref(), Some("a-invalid"));
            let live: serde_json::Value =
                serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(live["mcpServers"]["z-valid"], json!({"command":"echo"}));
            assert_eq!(live["unrelated"], "keep");
        }
        let live: toml::Value = toml::from_str(&fs::read_to_string(&codex).unwrap()).unwrap();
        assert_eq!(
            live["mcp_servers"]["codex_good"]["command"].as_str(),
            Some("echo")
        );
        assert_eq!(state.db.get_all_mcp_servers().unwrap().len(), 3);
        assert!(!serde_json::to_string(&report)
            .unwrap()
            .contains("private-sentinel"));
    }
}

#[test]
fn import_default_config_claude_persists_provider() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let settings_path = get_claude_settings_path();
    if let Some(parent) = settings_path.parent() {
        fs::create_dir_all(parent).expect("create claude settings dir");
    }
    let settings = json!({
        "env": {
            "ANTHROPIC_AUTH_TOKEN": "test-key",
            "ANTHROPIC_BASE_URL": "https://api.test"
        }
    });
    fs::write(
        &settings_path,
        serde_json::to_string_pretty(&settings).expect("serialize settings"),
    )
    .expect("seed claude settings.json");

    let mut config = MultiAppConfig::default();
    config.ensure_app(&AppType::Claude);
    let state = create_test_state_with_config(&config).expect("create test state");

    import_default_config_test_hook(&state, AppType::Claude)
        .expect("import default config succeeds");

    // 验证内存状态
    let providers = state
        .db
        .get_all_providers(AppType::Claude.as_str())
        .expect("get all providers");
    let current_id = state
        .db
        .get_current_provider(AppType::Claude.as_str())
        .expect("get current provider");
    assert_eq!(current_id.as_deref(), Some("default"));
    let default_provider = providers.get("default").expect("default provider");
    assert_eq!(
        default_provider.settings_config, settings,
        "default provider should capture live settings"
    );

    // 验证数据已持久化到数据库（v3.7.0+ 使用 SQLite 而非 config.json）
    let db_path = home.join(".fyagent").join("fyagent.db");
    assert!(
        db_path.exists(),
        "importing default config should persist to fyagent.db"
    );
}

#[test]
fn import_default_config_grokbuild_seeds_official_alongside_default() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let config_path = get_grok_config_path();
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent).expect("create grok config dir");
    }
    fs::write(
        &config_path,
        r#"[models]
default = "grok-4.5"

[model."grok-4.5"]
model = "grok-4.5"
base_url = "https://example.com/v1"
name = "Example"
api_key = "secret"
api_backend = "responses"
context_window = 500000
"#,
    )
    .expect("seed grok config.toml");

    let mut config = MultiAppConfig::default();
    config.ensure_app(&AppType::GrokBuild);
    let state = create_test_state_with_config(&config).expect("create test state");

    import_default_config_test_hook(&state, AppType::GrokBuild)
        .expect("import default config succeeds");

    let providers = state
        .db
        .get_all_providers(AppType::GrokBuild.as_str())
        .expect("get all providers");
    assert!(
        providers.get("default").is_some(),
        "live imported as default"
    );

    // 初次导入已有配置时应同时补出官方入口（其它应用靠首启动主播种，
    // grokbuild 种子晚于该 flag，挂在导入动作上）
    let official = providers
        .get("grokbuild-official")
        .expect("official seed ensured alongside import");
    assert_eq!(official.category.as_deref(), Some("official"));

    // 激活的仍是导入的原配置，官方入口只是备选
    let current_id = state
        .db
        .get_current_provider(AppType::GrokBuild.as_str())
        .expect("get current provider");
    assert_eq!(current_id.as_deref(), Some("default"));
}

#[test]
fn import_default_config_grokbuild_official_live_imports_official_as_current() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    // 官方登录态的 live：无自定义模型表（允许 MCP 等其它内容）。
    // 导入的正确结果 = Grok Official 成为当前供应商，而非报错。
    let config_path = get_grok_config_path();
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent).expect("create grok config dir");
    }
    fs::write(&config_path, "[mcp_servers.echo]\ncommand = \"echo\"\n")
        .expect("seed official-mode grok config.toml");

    let mut config = MultiAppConfig::default();
    config.ensure_app(&AppType::GrokBuild);
    let state = create_test_state_with_config(&config).expect("create test state");

    let imported = import_default_config_test_hook(&state, AppType::GrokBuild)
        .expect("official-mode live imports as the official provider");
    assert!(imported, "official-mode import should report success");

    let providers = state
        .db
        .get_all_providers(AppType::GrokBuild.as_str())
        .expect("get all providers");
    let official = providers
        .get("grokbuild-official")
        .expect("official entry ensured by import");
    assert_eq!(official.category.as_deref(), Some("official"));
    assert!(
        providers.get("default").is_none(),
        "official-mode live must not be imported as a custom default"
    );

    let current_id = state
        .db
        .get_current_provider(AppType::GrokBuild.as_str())
        .expect("get current provider");
    assert_eq!(
        current_id.as_deref(),
        Some("grokbuild-official"),
        "official entry should become current to mirror the live state"
    );
}

#[test]
fn startup_import_grokbuild_official_live_does_not_resurrect_official() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    // 启动自动导入走 service 层（lib.rs 启动循环直接调用它）：官方态 live
    // 必须报错且不产出任何条目——全项目惯例是启动自动导入只产出 default、
    // 从不产出官方条目，否则删掉的官方条目每次重启都会复活。
    // 官方态的成功导入只挂在手动导入的命令层。
    let config_path = get_grok_config_path();
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent).expect("create grok config dir");
    }
    fs::write(&config_path, "").expect("seed empty official-mode grok config.toml");

    let mut config = MultiAppConfig::default();
    config.ensure_app(&AppType::GrokBuild);
    let state = create_test_state_with_config(&config).expect("create test state");

    ProviderService::import_default_config(&state, AppType::GrokBuild)
        .expect_err("startup auto-import must not import official-mode live");

    let providers = state
        .db
        .get_all_providers(AppType::GrokBuild.as_str())
        .expect("get all providers");
    assert!(
        providers.is_empty(),
        "startup auto-import must not create any provider from official-mode live"
    );
}

#[test]
fn import_default_config_grokbuild_broken_custom_live_still_errors() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    // 有自定义痕迹但残缺（[models] 存在、缺 [model.*]）：必须报真实错误，
    // 不能被误判成官方态静默吞掉；官方入口仍由命令层前置 ensure 补出。
    let config_path = get_grok_config_path();
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent).expect("create grok config dir");
    }
    fs::write(&config_path, "[models]\ndefault = \"grok-4.5\"\n")
        .expect("seed broken custom grok config.toml");

    let mut config = MultiAppConfig::default();
    config.ensure_app(&AppType::GrokBuild);
    let state = create_test_state_with_config(&config).expect("create test state");

    import_default_config_test_hook(&state, AppType::GrokBuild)
        .expect_err("broken custom config should surface a validation error");

    let providers = state
        .db
        .get_all_providers(AppType::GrokBuild.as_str())
        .expect("get all providers");
    assert!(
        providers.get("grokbuild-official").is_some(),
        "official entry still appears via the pre-import ensure"
    );
    assert!(providers.get("default").is_none(), "nothing was imported");
    let current_id = state
        .db
        .get_current_provider(AppType::GrokBuild.as_str())
        .expect("get current provider");
    assert_ne!(
        current_id.as_deref(),
        Some("grokbuild-official"),
        "failed import must not silently activate the official entry"
    );
}

#[test]
fn import_default_config_without_live_file_returns_error() {
    use support::create_test_state;

    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let state = create_test_state().expect("create test state");

    let err = import_default_config_test_hook(&state, AppType::Claude)
        .expect_err("missing live file should error");
    match err {
        AppError::Localized { zh, .. } => assert!(
            zh.contains("Claude Code 配置文件不存在"),
            "unexpected error message: {zh}"
        ),
        AppError::Message(msg) => assert!(
            msg.contains("Claude Code 配置文件不存在"),
            "unexpected error message: {msg}"
        ),
        other => panic!("unexpected error variant: {other:?}"),
    }

    // 使用数据库架构，不再检查 config.json
    // 失败的导入不应该向数据库写入任何供应商
    let providers = state
        .db
        .get_all_providers(AppType::Claude.as_str())
        .expect("get all providers");
    assert!(
        providers.is_empty(),
        "failed import should not create any providers in database"
    );
}

#[test]
fn import_mcp_from_claude_creates_config_and_enables_servers() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let mcp_path = get_claude_mcp_path();
    let claude_json = json!({
        "mcpServers": {
            "echo": {
                "type": "stdio",
                "command": "echo"
            }
        }
    });
    fs::write(
        &mcp_path,
        serde_json::to_string_pretty(&claude_json).expect("serialize claude mcp"),
    )
    .expect("seed ~/.claude.json");

    let config = MultiAppConfig::default();
    let state = create_test_state_with_config(&config).expect("create test state");

    let changed = McpService::import_from_claude(&state).expect("import mcp from claude succeeds");
    assert!(
        changed > 0,
        "import should report inserted or normalized entries"
    );

    let servers = state.db.get_all_mcp_servers().expect("get all mcp servers");
    let entry = servers
        .get("echo")
        .expect("server imported into unified structure");
    assert!(
        entry.apps.claude,
        "imported server should have Claude app enabled"
    );

    // 验证数据已持久化到数据库
    let db_path = home.join(".fyagent").join("fyagent.db");
    assert!(
        db_path.exists(),
        "state.save should persist to fyagent.db when changes detected"
    );
}

#[test]
fn import_mcp_from_codex_does_not_rewrite_codex_config() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir).expect("create codex dir");
    let config_path = codex_dir.join("config.toml");
    let original = r#"# keep user formatting intact
model = "gpt-5"

[mcp.servers.legacy]
type = "stdio"
command = "echo"

[mcp_servers.echo]
type = "stdio"
command = "echo"
"#;
    fs::write(&config_path, original).expect("seed codex config");

    let state = create_test_state().expect("create test state");
    let changed = McpService::import_from_codex(&state).expect("import from codex");
    assert!(changed > 0, "should import servers from Codex config");

    let after = fs::read_to_string(&config_path).expect("read codex config");
    assert_eq!(
        after, original,
        "importing from Codex should not rewrite ~/.codex/config.toml"
    );
}

#[test]
fn import_mcp_from_codex_infers_http_from_url_without_type() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir).expect("create codex dir");
    // Codex 的 [mcp_servers.*] 没有 `type`：HTTP server 只带 `url`。
    fs::write(
        codex_dir.join("config.toml"),
        "[mcp_servers.remote]\nurl = \"https://mcp.example.com/mcp\"\n\n\
         [mcp_servers.remote.http_headers]\nAuthorization = \"Bearer x\"\n",
    )
    .expect("seed codex config");

    let state = create_test_state().expect("create test state");
    let changed = McpService::import_from_codex(&state).expect("import from codex");
    assert!(changed > 0, "should import the url-only server");

    let servers = state.db.get_all_mcp_servers().expect("get all mcp servers");
    let entry = servers.get("remote").expect("url-only server imported");
    assert_eq!(
        entry.server.get("type").and_then(|v| v.as_str()),
        Some("http"),
        "url-only Codex server must import as http, not stdio"
    );
    assert_eq!(
        entry.server.get("url").and_then(|v| v.as_str()),
        Some("https://mcp.example.com/mcp"),
        "url must be preserved"
    );
    assert_eq!(
        entry
            .server
            .get("headers")
            .and_then(|v| v.get("Authorization"))
            .and_then(|v| v.as_str()),
        Some("Bearer x"),
        "http_headers must map to headers"
    );
}

#[test]
fn import_mcp_from_claude_does_not_sync_existing_codex_enabled_server() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir).expect("create codex dir");
    let codex_config_path = codex_dir.join("config.toml");
    let codex_original = r#"[mcp.servers.keep_me]
type = "stdio"
command = "echo"
"#;
    fs::write(&codex_config_path, codex_original).expect("seed codex config");

    let claude_json = json!({
        "mcpServers": {
            "shared": {
                "command": "echo",
                "args": [],
                "env": {},
                "cwd": ""
            }
        }
    });
    fs::write(
        get_claude_mcp_path(),
        serde_json::to_string_pretty(&claude_json).expect("serialize claude mcp"),
    )
    .expect("seed claude mcp");

    let state = create_test_state().expect("create test state");
    state
        .db
        .save_mcp_server(&McpServer {
            id: "shared".to_string(),
            name: "shared".to_string(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                claude: false,
                codex: true,
                gemini: false,
                grokbuild: false,
                opencode: false,
                hermes: false,
                workbuddy: false,
                qoderwork: false,
                trae_work: false,
            },
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        })
        .expect("seed existing mcp server");

    let changed = McpService::import_from_claude(&state).expect("import from claude");
    assert_eq!(changed, 0, "existing server should not count as new");

    let after = fs::read_to_string(&codex_config_path).expect("read codex config");
    assert_eq!(
        after, codex_original,
        "importing from Claude should not sync an existing Codex-enabled server"
    );

    let servers = state.db.get_all_mcp_servers().expect("get all mcp servers");
    let shared = servers.get("shared").expect("shared server exists");
    assert!(
        shared.apps.claude,
        "import should enable Claude in database"
    );
    assert!(shared.apps.codex, "existing Codex flag should be preserved");
}

#[test]
fn import_mcp_from_claude_invalid_json_preserves_state() {
    use support::create_test_state;

    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let mcp_path = get_claude_mcp_path();
    fs::write(&mcp_path, "{\"mcpServers\":") // 不完整 JSON
        .expect("seed invalid ~/.claude.json");

    let state = create_test_state().expect("create test state");

    let err =
        McpService::import_from_claude(&state).expect_err("invalid json should bubble up error");
    match err {
        AppError::McpValidation(msg) => assert!(
            msg.contains("解析 ~/.claude.json 失败"),
            "unexpected error message: {msg}"
        ),
        other => panic!("unexpected error variant: {other:?}"),
    }

    // 使用数据库架构，检查 MCP 服务器未被写入
    let servers = state.db.get_all_mcp_servers().expect("get all mcp servers");
    assert!(
        servers.is_empty(),
        "failed import should not persist any MCP servers to database"
    );
}

/// "从应用导入"是 best-effort：单个应用的坏配置文件不阻断其余应用的
/// 导入，但失败必须聚合上报——历史实现逐应用 `unwrap_or(0)` 吞错，
/// 坏 config.toml 只会表现为"导入成功 0 个"，用户无从得知出了什么问题。
#[test]
fn import_from_all_apps_reports_broken_app_but_imports_the_rest() {
    use support::create_test_state;

    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    // 好的 ~/.claude.json：应正常导入
    let claude_json = json!({
        "mcpServers": {
            "alpha": { "type": "stdio", "command": "echo" }
        }
    });
    fs::write(
        get_claude_mcp_path(),
        serde_json::to_string_pretty(&claude_json).expect("serialize claude mcp"),
    )
    .expect("seed ~/.claude.json");

    // 坏的 ~/.codex/config.toml：解析必然失败
    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir).expect("create codex dir");
    fs::write(codex_dir.join("config.toml"), "not = = valid toml")
        .expect("seed broken codex config");

    let state = create_test_state().expect("create test state");

    let err = McpService::import_from_all_apps(&state)
        .expect_err("broken codex config must surface, not be swallowed as zero imports");
    let message = err.to_string();
    assert!(
        message.contains("codex"),
        "aggregated error should name the failing app, got: {message}"
    );

    // Codex 的失败不阻断 Claude：alpha 应已入库并启用 Claude
    let servers = state.db.get_all_mcp_servers().expect("get all mcp servers");
    let entry = servers
        .get("alpha")
        .expect("claude server imported despite codex failure");
    assert!(
        entry.apps.claude,
        "imported server should have Claude app enabled"
    );
}

#[test]
fn mcp_toml_parse_errors_do_not_expose_source_lines() {
    let _guard = test_mutex().lock().expect("acquire test mutex");
    reset_test_fs();
    let _home = ensure_test_home();
    let sentinel = "sk-sentinel-secret";

    let codex_path = get_codex_config_path();
    fs::create_dir_all(codex_path.parent().expect("codex parent")).expect("create codex dir");
    fs::write(&codex_path, format!("OPENAI_API_KEY = \"{sentinel}\n"))
        .expect("seed invalid codex config");

    let state = create_test_state().expect("create test state");
    let codex_error = McpService::import_from_codex(&state)
        .expect_err("invalid Codex TOML must fail")
        .to_string();
    assert!(codex_error.contains("Codex MCP 配置无法解析"));
    assert!(!codex_error.contains(sentinel));
    assert!(!codex_error.contains("OPENAI_API_KEY"));

    let grok_path = get_grok_config_path();
    fs::create_dir_all(grok_path.parent().expect("grok parent")).expect("create grok dir");
    fs::write(&grok_path, format!("API_KEY = \"{sentinel}\n")).expect("seed invalid grok config");
    let grok_error = McpService::import_from_grokbuild(&state)
        .expect_err("invalid Grok Build TOML must fail")
        .to_string();
    assert!(grok_error.contains("Grok Build MCP 配置无法解析"));
    assert!(!grok_error.contains(sentinel));
    assert!(!grok_error.contains("API_KEY"));
}

#[test]
fn cross_app_import_rejects_same_id_with_different_executable_spec() {
    let _guard = test_mutex().lock().expect("acquire test mutex");
    reset_test_fs();
    let _home = ensure_test_home();

    fs::write(
        get_claude_mcp_path(),
        serde_json::to_string_pretty(&json!({
            "mcpServers": {
                "shared": {
                    "type": "stdio",
                    "command": "claude-owned-command",
                    "args": ["--from", "claude"]
                }
            }
        }))
        .expect("serialize Claude MCP"),
    )
    .expect("seed Claude MCP");

    let codex_path = get_codex_config_path();
    fs::create_dir_all(codex_path.parent().expect("codex parent")).expect("create codex dir");
    let codex_original = r#"[mcp_servers.shared]
type = "stdio"
command = "codex-owned-command"
args = ["--from", "codex"]

[mcp_servers.codex-only]
type = "stdio"
command = "codex-only-command"
"#;
    fs::write(&codex_path, codex_original).expect("seed Codex MCP");

    let state = create_test_state().expect("create test state");
    assert_eq!(McpService::import_from_claude(&state).unwrap(), 1);
    let error = McpService::import_from_codex(&state)
        .expect_err("different specs under one ID must conflict")
        .to_string();
    assert!(error.contains("配置冲突"));

    let servers = state.db.get_all_mcp_servers().expect("read MCP servers");
    let shared = servers.get("shared").expect("Claude entry remains");
    assert!(shared.apps.claude);
    assert!(!shared.apps.codex, "conflict must not cross-enable Codex");
    assert_eq!(shared.server["command"], "claude-owned-command");
    assert!(
        !servers.contains_key("codex-only"),
        "preflight conflict must prevent partial persistence from the same app"
    );
    assert_eq!(
        fs::read_to_string(&codex_path).expect("read Codex MCP"),
        codex_original,
        "import conflict must not rewrite the target live config"
    );
}

#[test]
fn failed_live_cleanup_keeps_database_toggle_and_delete_retryable() {
    let _guard = test_mutex().lock().expect("acquire test mutex");
    reset_test_fs();
    let _home = ensure_test_home();

    fs::write(
        get_claude_mcp_path(),
        serde_json::to_string_pretty(&json!({
            "mcpServers": {
                "retry": { "type": "stdio", "command": "echo" }
            }
        }))
        .expect("serialize Claude MCP"),
    )
    .expect("seed Claude MCP");

    let codex_path = get_codex_config_path();
    fs::create_dir_all(codex_path.parent().expect("codex parent")).expect("create codex dir");
    fs::write(&codex_path, "[mcp_servers.retry\ncommand = \"echo\"")
        .expect("seed malformed Codex MCP");

    let state = create_test_state().expect("create test state");
    state
        .db
        .save_mcp_server(&McpServer {
            id: "retry".to_string(),
            name: "Retryable Server".to_string(),
            server: json!({ "type": "stdio", "command": "echo" }),
            apps: McpApps {
                claude: true,
                codex: true,
                ..McpApps::default()
            },
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        })
        .expect("seed MCP database row");

    McpService::toggle_app(&state, "retry", AppType::Codex, false)
        .expect_err("failed live cleanup must reject toggle");
    let after_toggle = state.db.get_all_mcp_servers().expect("read after toggle");
    assert!(
        after_toggle.get("retry").expect("row remains").apps.codex,
        "failed cleanup must preserve the enabled database flag"
    );

    McpService::delete_server(&state, "retry").expect_err("failed live cleanup must reject delete");
    let after_delete = state.db.get_all_mcp_servers().expect("read after delete");
    let retry = after_delete
        .get("retry")
        .expect("failed cleanup must preserve a row the user can retry");
    assert!(
        retry.apps.codex,
        "failed Codex cleanup must remain retryable"
    );
    assert!(
        !retry.apps.claude,
        "successful Claude cleanup must be committed before returning the later failure"
    );
    let claude_live: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(get_claude_mcp_path()).expect("read Claude MCP after partial delete"),
    )
    .expect("parse Claude MCP after partial delete");
    assert!(claude_live.pointer("/mcpServers/retry").is_none());
}

#[test]
fn set_mcp_enabled_for_codex_writes_live_config() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    // 创建 Codex 配置目录和文件
    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir).expect("create codex dir");
    fs::write(
        codex_dir.join("auth.json"),
        r#"{"OPENAI_API_KEY":"test-key"}"#,
    )
    .expect("create auth.json");
    fs::write(codex_dir.join("config.toml"), "").expect("create empty config.toml");

    let mut config = MultiAppConfig::default();
    config.ensure_app(&AppType::Codex);

    // v3.7.0: 使用统一结构
    config.mcp.servers = Some(HashMap::new());
    config.mcp.servers.as_mut().unwrap().insert(
        "codex-server".into(),
        McpServer {
            id: "codex-server".to_string(),
            name: "Codex Server".to_string(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                claude: false,
                codex: false, // 初始未启用
                gemini: false,
                grokbuild: false,
                opencode: false,
                hermes: false,
                workbuddy: false,
                qoderwork: false,
                trae_work: false,
            },
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        },
    );

    let state = create_test_state_with_config(&config).expect("create test state");

    // v3.7.0: 使用 toggle_app 替代 set_enabled
    McpService::toggle_app(&state, "codex-server", AppType::Codex, true)
        .expect("toggle_app should succeed");

    let servers = state.db.get_all_mcp_servers().expect("get all mcp servers");
    let entry = servers.get("codex-server").expect("codex server exists");
    assert!(
        entry.apps.codex,
        "server should have Codex app enabled after toggle"
    );

    let toml_path = fyagent_lib::get_codex_config_path();
    assert!(
        toml_path.exists(),
        "enabling server should trigger sync to ~/.codex/config.toml"
    );
    let toml_text = fs::read_to_string(&toml_path).expect("read codex config");
    assert!(
        toml_text.contains("codex-server"),
        "codex config should include the enabled server definition"
    );
}

fn assert_mcp_path_absent(path: &std::path::Path) {
    assert!(
        matches!(fs::symlink_metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
        "expected no file, directory or link at {}",
        path.display()
    );
}

fn assert_uninstalled_mcp_toggle_rejected(state: &fyagent_lib::AppState, id: &str, app: AppType) {
    let before = McpService::get_server_views(state).expect("read initial MCPs");
    assert_eq!(before[id].server.apps, McpApps::default());
    assert!(before[id].preconfigured_targets.is_empty());

    let error = McpService::toggle_app(state, id, app, true)
        .expect_err("an uninstalled target requires explicit preconfiguration");
    assert!(matches!(error, AppError::Conflict(_)), "{error:?}");

    let after = McpService::get_server_views(state).expect("read MCPs after rejection");
    assert_eq!(
        serde_json::to_value(after).expect("serialize final MCPs"),
        serde_json::to_value(before).expect("serialize initial MCPs"),
        "rejection must not change server definitions, app flags or preconfiguration"
    );
}

#[test]
fn enabling_codex_mcp_rejected_when_codex_dir_missing() {
    use support::create_test_state;

    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    // 确认 Codex 配置目录不存在（模拟“未安装/未运行过 Codex CLI”）
    assert!(
        !home.join(".codex").exists(),
        "~/.codex should not exist in fresh test environment"
    );

    let state = create_test_state().expect("create test state");

    // 先插入一个未启用 Codex 的 MCP 服务器（避免 upsert 触发同步）
    McpService::upsert_server(
        &state,
        McpServer {
            id: "codex-server".to_string(),
            name: "Codex Server".to_string(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                claude: false,
                codex: false,
                gemini: false,
                grokbuild: false,
                opencode: false,
                hermes: false,
                workbuddy: false,
                qoderwork: false,
                trae_work: false,
            },
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        },
    )
    .expect("insert server without syncing");

    assert_uninstalled_mcp_toggle_rejected(&state, "codex-server", AppType::Codex);
    assert_mcp_path_absent(&home.join(".codex"));
}

#[test]
fn upsert_mcp_server_disabling_app_removes_from_claude_live_config() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    // 模拟 Claude 已安装/已初始化：存在 ~/.claude 目录
    fs::create_dir_all(home.join(".claude")).expect("create ~/.claude dir");

    // 先创建一个启用 Claude 的 MCP 服务器
    let state = support::create_test_state().expect("create test state");
    McpService::upsert_server(
        &state,
        McpServer {
            id: "echo".to_string(),
            name: "echo".to_string(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                claude: true,
                codex: false,
                gemini: false,
                grokbuild: false,
                opencode: false,
                hermes: false,
                workbuddy: false,
                qoderwork: false,
                trae_work: false,
            },
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        },
    )
    .expect("upsert should sync to Claude live config");

    // 确认已写入 ~/.claude.json
    let mcp_path = get_claude_mcp_path();
    let text = fs::read_to_string(&mcp_path).expect("read ~/.claude.json");
    let v: serde_json::Value = serde_json::from_str(&text).expect("parse ~/.claude.json");
    assert!(
        v.pointer("/mcpServers/echo").is_some(),
        "echo should exist in Claude live config after enabling"
    );

    // 再次 upsert：取消勾选 Claude（apps.claude=false），应从 Claude live 配置中移除
    McpService::upsert_server(
        &state,
        McpServer {
            id: "echo".to_string(),
            name: "echo".to_string(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                claude: false,
                codex: false,
                gemini: false,
                grokbuild: false,
                opencode: false,
                hermes: false,
                workbuddy: false,
                qoderwork: false,
                trae_work: false,
            },
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        },
    )
    .expect("upsert disabling app should remove from Claude live config");

    let text = fs::read_to_string(&mcp_path).expect("read ~/.claude.json after disable");
    let v: serde_json::Value = serde_json::from_str(&text).expect("parse ~/.claude.json");
    assert!(
        v.pointer("/mcpServers/echo").is_none(),
        "echo should be removed from Claude live config after disabling"
    );
}

#[test]
fn projecting_an_app_continues_past_a_server_that_cannot_be_written() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();
    fs::create_dir_all(home.join(".gemini")).expect("create ~/.gemini/settings.json dir");
    let mcp_path = home.join(".gemini/settings.json");
    fs::write(
        &mcp_path,
        json!({"mcpServers": {"c-off": {"type": "stdio", "command": "old"}}}).to_string(),
    )
    .expect("seed ~/.gemini/settings.json.json");

    let state = support::create_test_state().expect("create test state");
    // 直接入库，绕过面板校验：规范不是对象的行可能来自云同步或旧数据。
    for (id, server, claude) in [
        ("a-broken", json!("not an object"), true),
        ("b-good", json!({"type": "stdio", "command": "echo"}), true),
        ("c-off", json!({"type": "stdio", "command": "old"}), false),
    ] {
        let server: McpServer = serde_json::from_value(json!({
            "id": id, "name": id, "server": server, "apps": {"gemini": claude}
        }))
        .expect("build server");
        state.db.save_mcp_server(&server).expect("save server");
    }

    let err = McpService::sync_enabled_for_app(&state, &AppType::Gemini)
        .expect_err("the broken server must still be reported");
    assert!(
        err.to_string().contains("a-broken"),
        "error should name the failed server: {err}"
    );

    assert!(err.to_string().contains("1 个 MCP 条目写入失败"));

    let text = fs::read_to_string(&mcp_path).expect("read ~/.gemini/settings.json.json");
    let v: serde_json::Value =
        serde_json::from_str(&text).expect("parse ~/.gemini/settings.json.json");
    assert!(
        v.pointer("/mcpServers/b-good").is_some(),
        "servers after the failed one must still be written"
    );
    assert!(
        v.pointer("/mcpServers/c-off").is_none(),
        "disabled servers after the failed one must still be removed"
    );
    assert!(v.pointer("/mcpServers/a-broken").is_none());
}

#[test]
fn import_mcp_from_multiple_apps_merges_enabled_flags() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    // 1) Claude: ~/.claude.json
    let mcp_path = get_claude_mcp_path();
    let claude_json = json!({
        "mcpServers": {
            "shared": {
                "type": "stdio",
                "command": "echo"
            }
        }
    });
    fs::write(
        &mcp_path,
        serde_json::to_string_pretty(&claude_json).expect("serialize claude mcp"),
    )
    .expect("seed ~/.claude.json");

    // 2) Codex: ~/.codex/config.toml
    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir).expect("create codex dir");
    fs::write(
        codex_dir.join("config.toml"),
        r#"[mcp_servers.shared]
type = "stdio"
command = "echo"
"#,
    )
    .expect("seed ~/.codex/config.toml");

    let state = support::create_test_state().expect("create test state");

    McpService::import_from_claude(&state).expect("import from claude");
    McpService::import_from_codex(&state).expect("import from codex");

    let servers = state.db.get_all_mcp_servers().expect("get all mcp servers");
    let entry = servers.get("shared").expect("shared server exists");
    assert!(entry.apps.claude, "shared should enable Claude");
    assert!(entry.apps.codex, "shared should enable Codex");
}

#[test]
fn import_mcp_from_gemini_sse_url_only_is_valid() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    // Gemini MCP 位于 ~/.gemini/settings.json
    let gemini_dir = home.join(".gemini");
    fs::create_dir_all(&gemini_dir).expect("create gemini dir");
    let settings_path = gemini_dir.join("settings.json");

    // Gemini SSE：只包含 url（Gemini 不使用 type 字段）
    let gemini_settings = json!({
        "mcpServers": {
            "sse-server": {
                "url": "https://example.com/sse"
            }
        }
    });
    fs::write(
        &settings_path,
        serde_json::to_string_pretty(&gemini_settings).expect("serialize gemini settings"),
    )
    .expect("seed ~/.gemini/settings.json");

    let state = support::create_test_state().expect("create test state");
    let changed = McpService::import_from_gemini(&state).expect("import from gemini");
    assert!(changed > 0, "should import at least 1 server");

    let servers = state.db.get_all_mcp_servers().expect("get all mcp servers");
    let entry = servers.get("sse-server").expect("sse-server exists");
    assert!(entry.apps.gemini, "imported server should enable Gemini");
    assert_eq!(
        entry.server.get("type").and_then(|v| v.as_str()),
        Some("sse"),
        "Gemini url-only server should be normalized to type=sse in unified structure"
    );
}

#[test]
fn enabling_gemini_mcp_rejected_when_gemini_dir_missing() {
    use support::create_test_state;

    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    // 确认 Gemini 配置目录不存在（模拟“未安装/未运行过 Gemini CLI”）
    assert!(
        !home.join(".gemini").exists(),
        "~/.gemini should not exist in fresh test environment"
    );

    let state = create_test_state().expect("create test state");

    // 先插入一个未启用 Gemini 的 MCP 服务器（避免 upsert 触发同步）
    McpService::upsert_server(
        &state,
        McpServer {
            id: "gemini-server".to_string(),
            name: "Gemini Server".to_string(),
            server: json!({
                "type": "sse",
                "url": "https://example.com/sse"
            }),
            apps: McpApps {
                claude: false,
                codex: false,
                gemini: false,
                grokbuild: false,
                opencode: false,
                hermes: false,
                workbuddy: false,
                qoderwork: false,
                trae_work: false,
            },
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        },
    )
    .expect("insert server without syncing");

    assert_uninstalled_mcp_toggle_rejected(&state, "gemini-server", AppType::Gemini);
    assert_mcp_path_absent(&home.join(".gemini"));
}

#[test]
fn enabling_claude_mcp_rejected_when_claude_config_absent() {
    use support::create_test_state;

    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    // 确认 Claude 相关目录/文件都不存在（模拟“未安装/未运行过 Claude”）
    assert!(
        !home.join(".claude").exists(),
        "~/.claude should not exist in fresh test environment"
    );
    assert!(
        !home.join(".claude.json").exists(),
        "~/.claude.json should not exist in fresh test environment"
    );

    let state = create_test_state().expect("create test state");

    // 先插入一个未启用 Claude 的 MCP 服务器（避免 upsert 触发同步）
    McpService::upsert_server(
        &state,
        McpServer {
            id: "claude-server".to_string(),
            name: "Claude Server".to_string(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                claude: false,
                codex: false,
                gemini: false,
                grokbuild: false,
                opencode: false,
                hermes: false,
                workbuddy: false,
                qoderwork: false,
                trae_work: false,
            },
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        },
    )
    .expect("insert server without syncing");

    assert_uninstalled_mcp_toggle_rejected(&state, "claude-server", AppType::Claude);
    assert_mcp_path_absent(&home.join(".claude"));
    assert_mcp_path_absent(&home.join(".claude.json"));
}

#[test]
fn explicit_default_claude_dir_keeps_default_split_mcp_path() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();
    let claude_dir = home.join(".claude");
    fs::create_dir_all(&claude_dir).expect("create explicit default claude dir");

    update_settings(AppSettings {
        claude_config_dir: Some(claude_dir.to_string_lossy().to_string()),
        ..AppSettings::default()
    })
    .expect("set explicit default claude config dir");

    assert_eq!(
        get_claude_mcp_path(),
        home.join(".claude.json"),
        "explicit default Claude dir should keep Claude Code's split MCP path"
    );

    let state = create_test_state().expect("create test state");
    McpService::upsert_server(
        &state,
        McpServer {
            id: "claude-default".to_string(),
            name: "Claude Default".to_string(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                claude: true,
                codex: false,
                gemini: false,
                grokbuild: false,
                opencode: false,
                hermes: false,
                workbuddy: false,
                qoderwork: false,
                trae_work: false,
            },
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        },
    )
    .expect("sync default Claude MCP");

    assert!(
        home.join(".claude.json").exists(),
        "default split MCP file should be written at home/.claude.json"
    );
    assert!(
        !claude_dir.join(".claude.json").exists(),
        "explicit default dir should not use nested .claude/.claude.json"
    );
}

#[test]
fn custom_claude_dir_writes_mcp_inside_config_dir() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();
    let custom_dir = home.join("profiles").join(".claude");
    fs::create_dir_all(&custom_dir).expect("create custom claude dir");

    update_settings(AppSettings {
        claude_config_dir: Some(custom_dir.to_string_lossy().to_string()),
        ..AppSettings::default()
    })
    .expect("set custom claude config dir");

    let expected_mcp_path = custom_dir.join(".claude.json");
    assert_eq!(
        get_claude_mcp_path(),
        expected_mcp_path,
        "custom Claude dir should keep MCP state inside the config dir"
    );

    let state = create_test_state().expect("create test state");
    McpService::upsert_server(
        &state,
        McpServer {
            id: "claude-custom".to_string(),
            name: "Claude Custom".to_string(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                claude: true,
                codex: false,
                gemini: false,
                grokbuild: false,
                opencode: false,
                hermes: false,
                workbuddy: false,
                qoderwork: false,
                trae_work: false,
            },
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        },
    )
    .expect("sync custom Claude MCP");

    assert!(
        expected_mcp_path.exists(),
        "custom Claude MCP file should be written inside custom dir"
    );
    assert!(
        !home.join("profiles").join(".claude.json").exists(),
        "custom Claude dir should not write sibling .claude.json"
    );
}

#[test]
fn custom_claude_dir_sync_does_not_copy_default_profile() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();
    let home_mcp_path = home.join(".claude.json");
    let default_profile = json!({
        "hasCompletedOnboarding": true,
        "projects": {
            "/home-project": {
                "hasTrustDialogAccepted": true
            }
        },
        "mcpServers": {
            "home-only": {
                "type": "stdio",
                "command": "home-command"
            }
        },
        "profileSentinel": "home-profile"
    });
    let default_profile_text =
        serde_json::to_string_pretty(&default_profile).expect("serialize default profile");
    fs::write(&home_mcp_path, &default_profile_text).expect("seed default Claude profile");

    let custom_dir = home.join("profiles").join("work").join(".claude");
    fs::create_dir_all(&custom_dir).expect("create custom claude dir");
    update_settings(AppSettings {
        claude_config_dir: Some(custom_dir.to_string_lossy().to_string()),
        ..AppSettings::default()
    })
    .expect("set custom claude config dir");

    let expected_mcp_path = custom_dir.join(".claude.json");
    assert_eq!(
        get_claude_mcp_path(),
        expected_mcp_path,
        "custom Claude dir should use nested .claude.json"
    );
    assert!(
        !expected_mcp_path.exists(),
        "custom profile should start without a live MCP file"
    );

    let state = create_test_state().expect("create test state");
    McpService::upsert_server(
        &state,
        McpServer {
            id: "custom-only".to_string(),
            name: "Custom Only".to_string(),
            server: json!({
                "type": "stdio",
                "command": "custom-command"
            }),
            apps: McpApps {
                claude: true,
                codex: false,
                gemini: false,
                grokbuild: false,
                opencode: false,
                hermes: false,
                workbuddy: false,
                qoderwork: false,
                trae_work: false,
            },
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        },
    )
    .expect("sync custom Claude MCP");

    let text = fs::read_to_string(&expected_mcp_path).expect("read custom Claude MCP");
    let value: serde_json::Value = serde_json::from_str(&text).expect("parse custom Claude MCP");
    let servers = value
        .get("mcpServers")
        .and_then(|v| v.as_object())
        .expect("custom profile should contain mcpServers");
    assert!(
        servers.contains_key("custom-only"),
        "custom profile should contain DB-managed Claude server"
    );
    assert!(
        !servers.contains_key("home-only"),
        "custom profile should not inherit default profile MCP servers"
    );
    assert!(
        value.get("hasCompletedOnboarding").is_none(),
        "custom profile should not inherit onboarding state"
    );
    assert!(
        value.get("projects").is_none(),
        "custom profile should not inherit project trust state"
    );
    assert!(
        value.get("profileSentinel").is_none(),
        "custom profile should not inherit unrelated default profile fields"
    );
    assert_eq!(
        fs::read_to_string(&home_mcp_path).expect("reread default Claude profile"),
        default_profile_text,
        "default Claude profile should remain unchanged"
    );
}

#[test]
fn custom_claude_dir_read_only_mcp_queries_do_not_create_profile() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();
    let home_mcp_path = home.join(".claude.json");
    fs::write(
        &home_mcp_path,
        serde_json::to_string_pretty(&json!({
            "mcpServers": {
                "home-only": {
                    "type": "stdio",
                    "command": "home-command"
                }
            },
            "profileSentinel": "home-profile"
        }))
        .expect("serialize default profile"),
    )
    .expect("seed default Claude profile");

    let custom_dir = home.join("profiles").join("work").join(".claude");
    fs::create_dir_all(&custom_dir).expect("create custom claude dir");
    update_settings(AppSettings {
        claude_config_dir: Some(custom_dir.to_string_lossy().to_string()),
        ..AppSettings::default()
    })
    .expect("set custom claude config dir");

    let expected_mcp_path = custom_dir.join(".claude.json");
    assert!(
        !expected_mcp_path.exists(),
        "custom profile should start without a live MCP file"
    );

    let status =
        futures::executor::block_on(get_claude_mcp_status()).expect("get Claude MCP status");
    assert_eq!(
        status.user_config_path,
        expected_mcp_path.to_string_lossy(),
        "status should report the custom profile MCP path"
    );
    assert!(
        !status.user_config_exists,
        "status should report missing custom profile MCP file"
    );
    let text =
        futures::executor::block_on(read_claude_mcp_config()).expect("read Claude MCP config");
    assert_eq!(text, None, "missing custom profile should read as None");
    assert!(
        !expected_mcp_path.exists(),
        "read-only MCP queries should not copy or create the custom profile"
    );
}

#[test]
fn sync_all_enabled_removes_known_disabled_but_preserves_unknown_live_entries() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let mcp_path = get_claude_mcp_path();
    fs::write(
        &mcp_path,
        serde_json::to_string_pretty(&json!({
            "mcpServers": {
                "managed-disabled": {
                    "type": "stdio",
                    "command": "echo"
                },
                "external-only": {
                    "type": "stdio",
                    "command": "external"
                }
            }
        }))
        .expect("serialize claude mcp"),
    )
    .expect("seed claude mcp");

    let state = create_test_state().expect("create test state");

    state
        .db
        .save_mcp_server(&McpServer {
            id: "managed-disabled".to_string(),
            name: "Managed Disabled".to_string(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                claude: false,
                codex: false,
                gemini: false,
                grokbuild: false,
                opencode: false,
                hermes: false,
                workbuddy: false,
                qoderwork: false,
                trae_work: false,
            },
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        })
        .expect("save disabled server");
    state
        .db
        .save_mcp_server(&McpServer {
            id: "managed-enabled".to_string(),
            name: "Managed Enabled".to_string(),
            server: json!({
                "type": "stdio",
                "command": "managed"
            }),
            apps: McpApps {
                claude: true,
                codex: false,
                gemini: false,
                grokbuild: false,
                opencode: false,
                hermes: false,
                workbuddy: false,
                qoderwork: false,
                trae_work: false,
            },
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        })
        .expect("save enabled server");

    McpService::sync_all_enabled(&state).expect("reconcile mcp");

    let text = fs::read_to_string(&mcp_path).expect("read claude mcp");
    let value: serde_json::Value = serde_json::from_str(&text).expect("parse claude mcp");
    let servers = value
        .get("mcpServers")
        .and_then(|entry| entry.as_object())
        .expect("mcpServers object");

    assert!(
        !servers.contains_key("managed-disabled"),
        "DB-known disabled server should be removed from live config"
    );
    assert!(
        servers.contains_key("managed-enabled"),
        "DB-known enabled server should be present in live config"
    );
    assert!(
        servers.contains_key("external-only"),
        "live entries unknown to DB should be preserved"
    );
}

#[test]
fn mcp_library_only_upsert_validates_before_persisting_without_native_writes() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let home = ensure_test_home();
    let state = create_test_state().unwrap();
    let mut server = McpServer {
        id: "library-fixture".into(),
        name: "Library fixture".into(),
        server: json!({"type":"stdio"}),
        apps: McpApps::default(),
        description: None,
        homepage: None,
        docs: None,
        tags: vec![],
    };
    let snapshot = || {
        state
            .db
            .export_sql_string()
            .unwrap()
            .lines()
            .filter(|line| !line.starts_with("-- 生成时间:"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let before = snapshot();
    assert!(McpService::upsert_server(&state, server.clone()).is_err());
    assert_eq!(snapshot(), before);
    for invalid_type in [json!(7), json!(null), json!(false), json!({})] {
        server.server = json!({"type":invalid_type,"command":"fixture-never-executed"});
        assert!(McpService::upsert_server(&state, server.clone()).is_err());
        assert_eq!(snapshot(), before);
    }
    server.server =
        json!({"type":"stdio","command":"fixture-never-executed","extension":{"keep":true}});
    McpService::upsert_server(&state, server.clone()).unwrap();
    let saved = state.db.get_all_mcp_servers().unwrap();
    assert_eq!(saved["library-fixture"].server, server.server);
    for native_dir in [".claude", ".codex", ".grok", ".config/opencode"] {
        assert!(!home.join(native_dir).exists(), "created {native_dir}");
    }
}

#[test]
fn claude_collection_failure_keeps_the_original_live_file() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    let path = get_claude_mcp_path();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let original = br#"{"mcpServers":{"unmanaged":{"command":"old"}}}"#;
    fs::write(&path, original).unwrap();
    let invalid: McpServer = serde_json::from_value(json!({
        "id": "a-invalid", "name": "Invalid", "server": {"type": "unknown"},
        "apps": {"claude": true}
    }))
    .unwrap();
    let valid: McpServer = serde_json::from_value(json!({
        "id": "z-valid", "name": "Valid", "server": {"command": "echo"},
        "apps": {"claude": true}
    }))
    .unwrap();
    state.db.save_mcp_server(&invalid).unwrap();
    state.db.save_mcp_server(&valid).unwrap();
    McpService::sync_enabled_for_app(&state, &AppType::Claude).unwrap_err();
    assert_eq!(fs::read(&path).unwrap(), original);
}
