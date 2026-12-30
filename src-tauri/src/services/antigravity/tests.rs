use super::importer::{
    inspect_gemini_md, preview_import, preview_import_with_caps, AntigravityConfigRoots,
    McpTransport, SkillScope, GEMINI_RULE_MAX_BYTES, REDACTED_VALUE,
};
use super::probe::{
    locate_agy_in_dirs, parse_login_status, parse_usage_json, parse_version_output,
    probe_agy_cli_with, validate_allowed_args, AgyAuthState, AgyProbeCommand, AgyProbeError,
};
use std::fs;
use std::time::Duration;

#[test]
fn probe_login_status_maps_documented_exit_codes() {
    let signed_in = parse_login_status(Some(0)).expect("exit 0 should be signed in");
    assert_eq!(signed_in.state, AgyAuthState::SignedIn);
    assert_eq!(signed_in.exit_code, Some(0));

    let signed_out = parse_login_status(Some(1)).expect("exit 1 should be signed out");
    assert_eq!(signed_out.state, AgyAuthState::SignedOut);
    assert_eq!(signed_out.exit_code, Some(1));

    let unexpected = parse_login_status(Some(2)).expect_err("exit 2 should fail honestly");
    assert!(matches!(
        unexpected,
        AgyProbeError::NonZeroExit {
            exit_code: Some(2),
            ..
        }
    ));

    let killed = parse_login_status(None).expect_err("missing exit code should fail honestly");
    assert!(matches!(
        killed,
        AgyProbeError::NonZeroExit {
            exit_code: None,
            ..
        }
    ));
}

#[test]
fn probe_allowlist_accepts_only_closed_readonly_commands() {
    assert_eq!(
        validate_allowed_args(&["--version"]),
        Ok(AgyProbeCommand::Version)
    );
    assert_eq!(
        validate_allowed_args(&["login", "--status"]),
        Ok(AgyProbeCommand::LoginStatus)
    );
    assert_eq!(
        validate_allowed_args(&["usage", "--json"]),
        Ok(AgyProbeCommand::UsageJson)
    );
    assert_eq!(
        validate_allowed_args(&["-p", "hello"]),
        Err(AgyProbeError::InvalidArguments)
    );
    assert_eq!(
        validate_allowed_args(&["login", "--no-browser"]),
        Err(AgyProbeError::InvalidArguments)
    );
    assert_eq!(
        validate_allowed_args(&[]),
        Err(AgyProbeError::InvalidArguments)
    );
}

#[test]
fn probe_parses_agy_1_6_usage_json_envelope() {
    let raw = r#"{
        "conversation_id": "conv-123",
        "status": "ok",
        "response": "sensitive text should not be stored",
        "usage": {
            "input_tokens": 120,
            "output_tokens": 45,
            "thinking_tokens": 12,
            "cache_read_tokens": 80,
            "total_tokens": 245
        },
        "command": {
            "name": "usage",
            "data": {
                "description": "Account quotas",
                "groups": [
                    {
                        "name": "Primary",
                        "description": "5h rolling",
                        "buckets": [
                            {
                                "id": "b1",
                                "name": "Pro",
                                "window": "5h",
                                "remaining_fraction": 0.75,
                                "reset_time": "2026-12-29T18:00:00Z"
                            },
                            {
                                "id": "b2",
                                "name": "InvalidFraction",
                                "remaining_fraction": 2.5
                            }
                        ]
                    }
                ]
            }
        }
    }"#;

    let report = parse_usage_json(raw).expect("valid envelope should parse");
    assert_eq!(report.status.as_deref(), Some("ok"));
    assert_eq!(report.description.as_deref(), Some("Account quotas"));
    assert_eq!(report.groups.len(), 1);
    assert_eq!(report.groups[0].buckets.len(), 2);
    assert_eq!(report.groups[0].buckets[0].remaining_fraction, Some(0.75));
    assert_eq!(report.groups[0].buckets[1].remaining_fraction, None);
    let usage = report
        .usage
        .as_ref()
        .expect("usage summary should be parsed");
    assert_eq!(usage.input_tokens, Some(120));
    assert_eq!(usage.output_tokens, Some(45));
    assert_eq!(usage.thinking_tokens, Some(12));
    assert_eq!(usage.cache_read_tokens, Some(80));
    assert_eq!(usage.total_tokens, Some(245));
    let serialized = serde_json::to_string(&report).expect("serialize");
    assert!(!serialized.contains("sensitive text should not be stored"));
}

#[test]
fn probe_parses_flat_usage_groups_and_rejects_malformed_json() {
    let flat = r#"{"groups":[{"name":"Weekly","buckets":[{"id":"w","remaining_fraction":0.5}]}]}"#;
    let parsed = parse_usage_json(flat).expect("flat groups shape should parse");
    assert_eq!(parsed.groups.len(), 1);
    assert_eq!(parsed.groups[0].buckets[0].remaining_fraction, Some(0.5));

    assert!(matches!(
        parse_usage_json(""),
        Err(AgyProbeError::MalformedJson { .. })
    ));
    assert!(matches!(
        parse_usage_json("{not valid"),
        Err(AgyProbeError::MalformedJson { .. })
    ));
    assert!(matches!(
        parse_usage_json("[]"),
        Err(AgyProbeError::MalformedJson { .. })
    ));
    assert!(matches!(
        parse_usage_json(r#"{"unrelated": true}"#),
        Err(AgyProbeError::MalformedJson { .. })
    ));
    assert!(matches!(
        parse_usage_json(r#"{"groups": "oops"}"#),
        Err(AgyProbeError::MalformedJson { .. })
    ));
}

#[test]
fn probe_handles_missing_binary_and_version_validation() {
    let tmp = tempfile::tempdir().expect("tempdir");
    assert_eq!(locate_agy_in_dirs(&[tmp.path().to_path_buf()]), None);

    let report = probe_agy_cli_with(None, Duration::from_secs(1));
    assert!(!report.installed);
    assert_eq!(report.auth_state, AgyAuthState::Unknown);
    assert_eq!(report.auth_error, Some(AgyProbeError::NotInstalled));

    let missing_report = probe_agy_cli_with(
        Some(tmp.path().join("missing-agy.exe")),
        Duration::from_secs(1),
    );
    assert!(!missing_report.installed);
    assert_eq!(
        missing_report.auth_error,
        Some(AgyProbeError::InvalidExecutable)
    );

    assert_eq!(parse_version_output("1.6.5\n"), Some("1.6.5".to_string()));
    assert_eq!(parse_version_output("   \n\t "), None);
    assert_eq!(parse_version_output("1.6.5; rm -rf /"), None);
}

#[test]
fn importer_redacts_mcp_secrets_completely() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let config_dir = tmp.path().join(".gemini").join("config");
    fs::create_dir_all(&config_dir).expect("create config dir");

    let secret_env = "SUPER_SECRET_ENV_VALUE_987";
    let secret_header = "Bearer SECRET_HEADER_VALUE_654";
    let secret_query = "SECRET_QUERY_TOKEN_321";
    let secret_arg = "SECRET_CLI_FLAG_VALUE_111";

    let mcp_json = format!(
        r#"{{
            "mcpServers": {{
                "local-stdio": {{
                    "command": "node",
                    "args": ["server.js", "--api-key={secret_arg}", "--token", "ANOTHER_SECRET_222", "--port", "3000", "HTTPS://user:pass@example.com/cli?api_key={secret_query}#frag", "--endpoint=HtTp://user:pass@example.com/alt?token={secret_arg}#frag"],
                    "env": {{
                        "GEMINI_API_KEY": "{secret_env}",
                        "SAFE_FLAG": "NORMAL_NON_SECRET_VALUE"
                    }}
                }},
                "remote-http": {{
                    "serverUrl": "https://user:pass@example.com/mcp?api_key={secret_query}#frag",
                    "headers": {{
                        "Authorization": "{secret_header}",
                        "X-Custom": "CUSTOM_HEADER_VAL_444"
                    }},
                    "disabled": true
                }}
            }}
        }}"#
    );
    fs::write(config_dir.join("mcp_config.json"), mcp_json).expect("write mcp_config.json");

    let roots = AntigravityConfigRoots::from_home(tmp.path());
    let preview = preview_import(&roots);
    let serialized = serde_json::to_string(&preview).expect("serialize preview");

    for forbidden in [
        secret_env,
        secret_header,
        secret_query,
        secret_arg,
        "ANOTHER_SECRET_222",
        "NORMAL_NON_SECRET_VALUE",
        "CUSTOM_HEADER_VAL_444",
        "user:pass",
        "#frag",
    ] {
        assert!(
            !serialized.contains(forbidden),
            "preview must never leak secret or env/header value: {forbidden}"
        );
    }

    assert!(preview.mcp_config.exists);
    assert_eq!(preview.mcp_config.servers.len(), 2);

    let stdio = &preview.mcp_config.servers[0];
    assert_eq!(stdio.name, "local-stdio");
    assert_eq!(stdio.transport, McpTransport::Stdio);
    assert_eq!(
        stdio.args_redacted[1],
        format!("--api-key={REDACTED_VALUE}")
    );
    assert_eq!(stdio.args_redacted[2], "--token");
    assert_eq!(stdio.args_redacted[3], REDACTED_VALUE);
    assert_eq!(stdio.args_redacted[4], "--port");
    assert_eq!(stdio.args_redacted[5], "3000");
    assert_eq!(stdio.args_redacted[6], "https://example.com/cli");
    assert_eq!(stdio.args_redacted[7], "--endpoint=http://example.com/alt");
    assert_eq!(stdio.env_keys.len(), 2);
    assert_eq!(stdio.env_keys[0].name, "GEMINI_API_KEY");
    assert!(stdio.env_keys[0].sensitive);
    assert_eq!(stdio.env_keys[1].name, "SAFE_FLAG");
    assert!(!stdio.env_keys[1].sensitive);

    let http = &preview.mcp_config.servers[1];
    assert_eq!(http.name, "remote-http");
    assert_eq!(http.transport, McpTransport::StreamableHttp);
    assert!(http.legacy_server_url_key);
    assert!(http.disabled);
    assert_eq!(
        http.url_sanitized.as_deref(),
        Some("https://example.com/mcp")
    );
    assert_eq!(http.header_keys[0].name, "Authorization");
    assert!(http.header_keys[0].sensitive);
}

#[test]
fn importer_lists_user_skills_and_excludes_builtin() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let user_skill = tmp.path().join(".agents").join("skills").join("my-skill");
    let builtin_nested = tmp
        .path()
        .join(".agents")
        .join("skills")
        .join("builtin")
        .join("sys-skill");
    let no_md = tmp.path().join(".agents").join("skills").join("empty-dir");
    let runtime_builtin = tmp
        .path()
        .join(".gemini")
        .join("antigravity-cli")
        .join("builtin")
        .join("skills")
        .join("internal-tool");

    fs::create_dir_all(&user_skill).expect("create user skill");
    fs::create_dir_all(&builtin_nested).expect("create builtin nested");
    fs::create_dir_all(&no_md).expect("create empty dir");
    fs::create_dir_all(&runtime_builtin).expect("create runtime builtin");

    fs::write(
        user_skill.join("SKILL.md"),
        "---\nname: custom-reviewer\ndescription: Reviews Rust PRs safely\n---\n# Body\n",
    )
    .expect("write SKILL.md");
    fs::write(
        builtin_nested.join("SKILL.md"),
        "---\nname: should-skip\n---\n",
    )
    .expect("write builtin SKILL.md");
    fs::write(
        runtime_builtin.join("SKILL.md"),
        "---\nname: should-skip-runtime\n---\n",
    )
    .expect("write runtime builtin SKILL.md");

    let roots = AntigravityConfigRoots::from_home(tmp.path());
    let preview = preview_import(&roots);

    assert_eq!(preview.skills.skills.len(), 1);
    let skill = &preview.skills.skills[0];
    assert_eq!(skill.name, "custom-reviewer");
    assert_eq!(
        skill.description.as_deref(),
        Some("Reviews Rust PRs safely")
    );
    assert_eq!(skill.dir_name, "my-skill");
    assert_eq!(skill.scope, SkillScope::UserAgents);
    assert!(preview.skills.excluded_builtin_count >= 2);
}

#[test]
fn importer_parses_projects_json_and_config_project_files() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let gemini_dir = tmp.path().join(".gemini");
    let config_projects = gemini_dir.join("config").join("projects");
    fs::create_dir_all(&config_projects).expect("create config projects");

    fs::write(
        gemini_dir.join("projects.json"),
        r#"{
            "projects": {
                "repo-a": { "name": "Alpha", "path": "workspaces/alpha" },
                "workspaces/beta": "Beta"
            }
        }"#,
    )
    .expect("write projects.json");

    fs::write(
        config_projects.join("gamma.json"),
        r#"{"id": "proj-gamma", "name": "Gamma", "projectResources": {}}"#,
    )
    .expect("write gamma.json");

    let roots = AntigravityConfigRoots::from_home(tmp.path());
    let preview = preview_import(&roots);

    assert!(preview.projects.exists);
    assert!(preview.projects.warnings.is_empty());
    assert_eq!(preview.projects.projects.len(), 3);
    assert!(preview.projects.projects.iter().any(
        |p| p.name.as_deref() == Some("Alpha") && p.path.as_deref() == Some("workspaces/alpha")
    ));
    assert!(
        preview
            .projects
            .projects
            .iter()
            .any(|p| p.name.as_deref() == Some("Beta")
                && p.path.as_deref() == Some("workspaces/beta"))
    );
    assert!(preview
        .projects
        .projects
        .iter()
        .any(|p| p.id.as_deref() == Some("proj-gamma") && p.name.as_deref() == Some("Gamma")));
}

#[test]
fn importer_reports_gemini_md_budget_metadata_without_raw_dump() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let gemini_dir = tmp.path().join(".gemini");
    fs::create_dir_all(&gemini_dir).expect("create gemini dir");

    let marker = "UNIQUE_RULE_BODY_CONTENT_MUST_NOT_APPEAR";
    let body = format!(
        "{marker}\n{}",
        "a".repeat(GEMINI_RULE_MAX_BYTES as usize + 500)
    );
    let rule_path = gemini_dir.join("GEMINI.md");
    fs::write(&rule_path, &body).expect("write GEMINI.md");

    let preview = inspect_gemini_md(&gemini_dir, &rule_path, 1024 * 1024);
    assert!(preview.exists);
    assert!(!preview.oversized);
    assert_eq!(preview.byte_len, body.len() as u64);
    assert_eq!(preview.char_count, Some(body.chars().count()));
    assert!(preview.exceeds_rule_byte_budget);
    assert!(preview.estimated_tokens.unwrap_or(0) > 0);
    let serialized = serde_json::to_string(&preview).expect("serialize");
    assert!(!serialized.contains(marker));
}

#[test]
fn importer_handles_missing_directories_and_oversized_caps() {
    let empty_tmp = tempfile::tempdir().expect("tempdir");
    let empty_roots = AntigravityConfigRoots::from_home(empty_tmp.path());
    let empty_preview = preview_import(&empty_roots);
    assert!(!empty_preview.mcp_config.exists);
    assert!(empty_preview.mcp_config.servers.is_empty());
    assert!(empty_preview.mcp_config.warnings.is_empty());
    assert!(empty_preview.skills.skills.is_empty());
    assert!(!empty_preview.projects.exists);
    assert!(empty_preview.projects.projects.is_empty());
    assert!(empty_preview.gemini_md.is_empty());

    let capped_tmp = tempfile::tempdir().expect("tempdir");
    let config_dir = capped_tmp.path().join(".gemini").join("config");
    fs::create_dir_all(&config_dir).expect("create config dir");
    fs::write(
        config_dir.join("mcp_config.json"),
        format!(
            r#"{{"mcpServers":{{"x":{{"command":"{}"}}}}}}"#,
            "z".repeat(256)
        ),
    )
    .expect("write oversized mcp_config.json");
    fs::write(
        capped_tmp.path().join(".gemini").join("GEMINI.md"),
        "r".repeat(512),
    )
    .expect("write oversized GEMINI.md");

    let capped_roots = AntigravityConfigRoots::from_home(capped_tmp.path());
    let capped_preview = preview_import_with_caps(&capped_roots, 64, 128, 64);
    assert!(capped_preview.mcp_config.servers.is_empty());
    assert!(!capped_preview.mcp_config.warnings.is_empty());
    assert_eq!(capped_preview.gemini_md.len(), 1);
    assert!(capped_preview.gemini_md[0].oversized);
    assert_eq!(capped_preview.gemini_md[0].byte_len, 512);
    assert_eq!(capped_preview.gemini_md[0].char_count, None);
}
