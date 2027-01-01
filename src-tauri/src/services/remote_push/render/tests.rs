#![cfg(test)]
use super::*;
use crate::app_config::McpApps;

#[test]
#[serial_test::serial]
fn ssh_mcp_bundle_protects_files_with_credentials_in_the_original_server() {
    // AppState initializes its OAuth store from the app config directory.
    struct RestoreTestHome(Option<std::ffi::OsString>);
    impl Drop for RestoreTestHome {
        fn drop(&mut self) {
            match self.0.take() {
                Some(old) => std::env::set_var("FYAGENT_TEST_HOME", old),
                None => std::env::remove_var("FYAGENT_TEST_HOME"),
            }
        }
    }
    let home = tempfile::tempdir().unwrap();
    let _restore = RestoreTestHome(std::env::var_os("FYAGENT_TEST_HOME"));
    std::env::set_var("FYAGENT_TEST_HOME", home.path());
    let state = AppState::new(std::sync::Arc::new(
        crate::database::Database::memory().unwrap(),
    ));
    let selection = RemotePushSelection {
        include_mcp: true,
        include_models: false,
        include_prompts: false,
        include_skills: false,
        model_targets: Vec::new(),
    };
    let cases = [
        (
            "plain",
            json!({"command":"mcp", "args":["--verbose"]}),
            false,
        ),
        (
            "flag",
            json!({"command":"mcp", "args":["--api-key", "fixture"]}),
            true,
        ),
        (
            "wrapped",
            json!({"command":"cmd", "args":["/c", "sk-wrapper-fixture"]}),
            true,
        ),
        (
            "bearer_env_ref",
            json!({"type":"http", "url":"https://example.test", "bearer_token_env_var":"API_TOKEN"}),
            false,
        ),
        (
            "query",
            json!({"type":"http", "url":"https://example.test/mcp?token=fixture"}),
            true,
        ),
        (
            "signed_url",
            json!({"type":"http", "url":"https://mcp.example.com/sse?sig=opaque_signed_canary_9911"}),
            true,
        ),
        (
            "nested_signed_url",
            json!({"type":"http", "url":"https://relay.test/?next=https%253A%252F%252Fsvc.test%252Fmcp%253Fsig%253Dnested_signed_canary_458"}),
            true,
        ),
        (
            "url_path",
            json!({"type":"http", "url":"https://example.test/mcp/%73k-proj-path-canary"}),
            true,
        ),
        (
            "url_query_value",
            json!({"type":"http", "url":"https://example.test/?page=%67hp_query_canary"}),
            true,
        ),
        (
            "url_fragment",
            json!({"type":"http", "url":"https://example.test/#%65yJfragment.canary"}),
            true,
        ),
        (
            "url_fragment_value",
            json!({"type":"http", "url":"https://example.test/#route?p=Bearer+fragment-canary"}),
            true,
        ),
        (
            "malformed_url",
            json!({"type":"http", "url":"https://bad host/mcp/%73k-proj-path-canary"}),
            true,
        ),
        (
            "env",
            json!({"command":"mcp", "env":{"API_KEY":"fixture"}}),
            true,
        ),
        (
            "headers",
            json!({"type":"http", "url":"https://example.test", "headers":{"Authorization":"Bearer fixture"}}),
            true,
        ),
        (
            "http_headers",
            json!({"type":"http", "url":"https://example.test", "http_headers":{"Authorization":"Bearer fixture"}}),
            true,
        ),
        (
            "extra",
            json!({"command":"mcp", "extension":{"client_secret":"fixture"}}),
            true,
        ),
    ];
    for (case, spec, expected) in cases {
        state
            .db
            .save_mcp_server(&McpServer {
                id: "fixture".into(),
                name: "Fixture".into(),
                server: spec,
                apps: McpApps {
                    claude: true,
                    codex: true,
                    opencode: true,
                    ..Default::default()
                },
                description: None,
                homepage: None,
                docs: None,
                tags: Vec::new(),
            })
            .unwrap();
        let bundle =
            render_remote_push_bundle_with_mapping(&state, &selection, None, "backup").unwrap();
        assert_eq!(bundle.files.len(), 3, "{case}");
        for (path, expected_secret, expected_mode) in [
            (".claude/mcp.json", expected, "600"),
            (
                ".codex/config.toml",
                expected || case == "bearer_env_ref",
                if expected || case == "bearer_env_ref" {
                    "600"
                } else {
                    "644"
                },
            ),
            (
                ".config/opencode/opencode.json",
                expected,
                if expected { "600" } else { "644" },
            ),
        ] {
            let file = bundle
                .files
                .iter()
                .find(|f| f.remote_rel_path == path)
                .unwrap();
            assert_eq!(file.contains_secret, expected_secret, "{case} {path}");
            assert_eq!(file.mode, expected_mode, "{case} {path}");
        }
        assert!(!bundle
            .warnings
            .iter()
            .any(|w| w.contains("sk-wrapper-fixture")));
    }
}

#[test]
fn renders_valid_codex_toml_and_opencode_and_omp_configs() {
    let mut warnings = Vec::new();
    let mcp = [
        McpServer {
            id: "my.mcp".to_string(),
            name: "First".to_string(),
            server: json!({
                "command": "npx",
                "args": ["-y", "mcp-a"],
                "cwd": "/tmp",
                "enabled_tools": [], "disabled_tools": [],
                "tools": {"my.tool": {"approval_mode": "prompt"}},
                "timeout": 99,
                "env": { "API_TOKEN": "tok-123" }
            }),
            apps: McpApps {
                codex: true,
                opencode: true,
                ..Default::default()
            },
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        },
        McpServer {
            id: "my/mcp".to_string(),
            name: "Second colliding slug".to_string(),
            server: json!({
                "type": "http",
                "url": "https://mcp.example.com/sse",
                "headers": { "Authorization": "Bearer xyz" }
            }),
            apps: McpApps {
                codex: true,
                opencode: true,
                ..Default::default()
            },
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        },
    ]
    .iter()
    .filter_map(|s| RemoteMcpServer::for_posix(s, &mut warnings))
    .collect::<Vec<_>>();

    let (toml_text, has_secrets) = render_codex_config_toml(
        "deepseek",
        "DeepSeek",
        "https://api.deepseek.com/v1",
        "deepseek-chat",
        Some(ApiProtocol::Chat),
        &mcp,
        &mut warnings,
    );
    assert!(has_secrets);
    let parsed: toml::Value = toml::from_str(&toml_text).expect("valid deduplicated codex toml");
    assert_eq!(
        parsed.get("model").and_then(|v| v.as_str()),
        Some("deepseek-chat")
    );
    let mcp_tables = parsed
        .get("mcp_servers")
        .and_then(|v| v.as_table())
        .expect("mcp_servers table");
    let local = crate::mcp::codex_server_to_toml_table(&mcp[0].spec.server).unwrap();
    let local: toml::Table =
        toml::from_str(&toml_edit::DocumentMut::from(local).to_string()).unwrap();
    assert_eq!(mcp_tables["my-mcp"].as_table(), Some(&local));
    assert_eq!(local["enabled_tools"].as_array().unwrap().len(), 0);
    assert_eq!(local["disabled_tools"].as_array().unwrap().len(), 0);
    assert_eq!(
        local["tools"]["my.tool"]["approval_mode"].as_str(),
        Some("prompt")
    );
    assert!(!local.contains_key("timeout"));
    assert!(mcp_tables.contains_key("my-mcp-2"));

    let oc_model = ProjectedModelConfig {
        target: BatchSetupTargetId::Opencode,
        provider_id: "deepseek".to_string(),
        provider_name: "DeepSeek".to_string(),
        base_url: "https://api.deepseek.com/v1".to_string(),
        model_id: "deepseek-chat".to_string(),
        extra_model_ids: Vec::new(),
        protocol: Some(ApiProtocol::Chat),
        has_secret_in_pack: true,
    };
    let oc = render_opencode_json(&oc_model, "sk-test", &mcp, &mut warnings).unwrap();
    let oc_json: Value = serde_json::from_slice(&oc).expect("valid opencode json");
    assert_eq!(
        oc_json.get("model").and_then(Value::as_str),
        Some("deepseek/deepseek-chat")
    );
    // Must use OpenCode's native `type: "local"` + `command: [...]` + `environment` schema!
    assert_eq!(oc_json["mcp"]["my.mcp"]["type"].as_str(), Some("local"));
    assert_eq!(
        oc_json["mcp"]["my.mcp"]["environment"]["API_TOKEN"].as_str(),
        Some("tok-123")
    );
    assert_eq!(oc_json["mcp"]["my/mcp"]["type"].as_str(), Some("remote"));

    let (models_yml, config_yml) = render_omp_files(
        "deepseek",
        "https://api.deepseek.com/v1",
        "deepseek-chat",
        "sk-test",
        Some(ApiProtocol::Chat),
    );
    let yml_val: serde_yaml::Value =
        serde_yaml::from_str(&models_yml).expect("valid omp models yaml");
    assert!(yml_val.get("providers").is_some());
    let cfg_val: serde_yaml::Value =
        serde_yaml::from_str(&config_yml).expect("valid omp config yaml");
    assert_eq!(
        cfg_val["modelRoles"]["default"].as_str(),
        Some("deepseek/deepseek-chat")
    );
}

#[test]
fn validates_custom_path_mappings_and_blocks_traversal() {
    let ok = validate_path_mapping(&RemotePathMapping {
        home_root: Some("~/work/profile".to_string()),
        claude_dir: Some(".claude-alt".to_string()),
        codex_dir: None,
        opencode_dir: Some(".config/opencode-dev".to_string()),
        omp_dir: None,
    })
    .unwrap();
    assert_eq!(ok.home_root.as_deref(), Some("~/work/profile"));
    assert_eq!(ok.display_prefix, "~/work/profile/");
    assert_eq!(ok.claude_dir, ".claude-alt");
    assert_eq!(ok.codex_dir, ".codex");
    assert_eq!(ok.opencode_dir, ".config/opencode-dev");

    assert!(validate_path_mapping(&RemotePathMapping {
        home_root: Some("~/../etc".to_string()),
        ..Default::default()
    })
    .is_err());
    assert!(validate_path_mapping(&RemotePathMapping {
        home_root: Some("/".to_string()),
        ..Default::default()
    })
    .is_err());
    assert!(validate_path_mapping(&RemotePathMapping {
        claude_dir: Some("/abs/path".to_string()),
        ..Default::default()
    })
    .is_err());
    assert!(validate_path_mapping(&RemotePathMapping {
        codex_dir: Some("foo;rm -rf /".to_string()),
        ..Default::default()
    })
    .is_err());
}

#[test]
fn normalizes_windows_cmd_wrapper_and_skips_drive_paths_for_posix_targets() {
    let mut warnings = Vec::new();
    let wrapped = McpServer {
        id: "playwright".to_string(),
        name: "Playwright".to_string(),
        server: json!({
            "type": "stdio",
            "command": "cmd",
            "args": ["/c", "npx", "-y", "@playwright/mcp@latest"],
            "cwd": "C:\\Users\\demo\\project"
        }),
        apps: McpApps {
            claude: true,
            ..Default::default()
        },
        description: None,
        homepage: None,
        docs: None,
        tags: Vec::new(),
    };
    let normalized = normalize_mcp_server_for_posix(&wrapped, &mut warnings).unwrap();
    assert_eq!(normalized.server["command"], "npx");
    assert_eq!(
        normalized.server["args"],
        json!(["-y", "@playwright/mcp@latest"])
    );
    assert!(normalized.server.get("cwd").is_none());
    assert!(warnings.iter().any(|w| w.contains("cmd /c")));
    assert!(warnings.iter().any(|w| w.contains("cwd")));

    let local_exe = McpServer {
        id: "local-tool".to_string(),
        name: "Local Exe".to_string(),
        server: json!({
            "type": "stdio",
            "command": "C:\\tools\\my-mcp.exe",
            "args": []
        }),
        apps: McpApps {
            claude: true,
            ..Default::default()
        },
        description: None,
        homepage: None,
        docs: None,
        tags: Vec::new(),
    };
    assert!(normalize_mcp_server_for_posix(&local_exe, &mut warnings).is_none());
    assert!(warnings.iter().any(|w| w.contains("local-tool")));
}

#[test]
#[serial_test::serial]
fn renders_all_seven_app_prompts_including_hermes_soul_openclaw_and_grokbuild() {
    use crate::{app_config::AppType, database::Database, prompt::Prompt};
    use std::sync::Arc;

    // Projection prefers live prompts over saved ones. Keep the seven
    // fixtures independent of both local files and concurrent test homes.
    let home = tempfile::tempdir().expect("prompt test home");
    let _home = crate::config::TestHomeGuard::set(home.path());
    let state = AppState::new(Arc::new(Database::memory().expect("memory db")));
    let cases = [
        (
            AppType::Claude,
            "p-claude",
            ".claude/CLAUDE.md",
            "# Claude persona\n",
        ),
        (
            AppType::Codex,
            "p-codex",
            ".codex/AGENTS.md",
            "# Codex persona\n",
        ),
        (
            AppType::Gemini,
            "p-gemini",
            ".gemini/GEMINI.md",
            "# Gemini persona\n",
        ),
        (
            AppType::OpenCode,
            "p-opencode",
            ".config/opencode/AGENTS.md",
            "# OpenCode persona\n",
        ),
        (
            AppType::GrokBuild,
            "p-grok",
            ".grok/AGENTS.md",
            "# Grok Build persona\n",
        ),
        (
            AppType::OpenClaw,
            "p-openclaw",
            ".openclaw/AGENTS.md",
            "# OpenClaw persona\n",
        ),
        (
            AppType::Hermes,
            "p-hermes",
            ".hermes/SOUL.md",
            "# Hermes SOUL persona\n",
        ),
    ];

    for (app, id, _, body) in &cases {
        state
            .db
            .save_prompt(
                app.as_str(),
                &Prompt {
                    id: (*id).to_string(),
                    name: format!("{} rule", app.as_str()),
                    content: (*body).to_string(),
                    description: None,
                    enabled: true,
                    created_at: Some(1_700_000_000),
                    updated_at: Some(1_700_000_000),
                },
            )
            .expect("save prompt");
    }

    let selection = RemotePushSelection {
        include_models: false,
        include_mcp: false,
        include_prompts: true,
        include_skills: false,
        model_targets: Vec::new(),
    };
    let bundle =
        render_remote_push_bundle_with_mapping(&state, &selection, None, ".fyagent-backups")
            .expect("render 7-app prompts bundle");

    for (_, _, expected_rel, expected_body) in &cases {
        let rendered = bundle
            .files
            .iter()
            .find(|f| f.remote_rel_path == *expected_rel)
            .unwrap_or_else(|| panic!("missing rendered prompt file: {expected_rel}"));
        assert_eq!(rendered.category, RemoteFileCategory::GlobalPrompt);
        assert_eq!(rendered.mode, "644");
        assert_eq!(
            std::str::from_utf8(rendered.content.as_slice()).unwrap(),
            *expected_body
        );
    }
}
