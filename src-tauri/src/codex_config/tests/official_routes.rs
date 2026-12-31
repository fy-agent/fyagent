use super::*;

#[test]
fn unified_session_bucket_injects_for_empty_official_config() {
    let injected = inject_codex_unified_session_bucket("").expect("inject");
    let doc: toml::Table = toml::from_str(&injected).expect("parse injected config");

    assert_eq!(
        doc.get("model_provider").and_then(|v| v.as_str()),
        Some(FYAGENT_CODEX_MODEL_PROVIDER_ID)
    );
    let custom = doc["model_providers"][FYAGENT_CODEX_MODEL_PROVIDER_ID]
        .as_table()
        .expect("custom provider table");
    assert_eq!(custom.get("name").and_then(|v| v.as_str()), Some("OpenAI"));
    assert_eq!(
        custom.get("requires_openai_auth").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        custom.get("supports_websockets").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        custom.get("wire_api").and_then(|v| v.as_str()),
        Some("responses")
    );
}

#[test]
fn official_proxy_route_uses_native_auth_and_local_responses_provider() {
    let input = r#"model = "gpt-5.4"
experimental_bearer_token = "PROXY_MANAGED"

[mcp_servers.example]
command = "example"
"#;
    let output = apply_codex_official_proxy_route(input, "http://127.0.0.1:15721/v1")
        .expect("apply official proxy route");
    let doc: toml::Value = toml::from_str(&output).expect("parse output");

    assert_eq!(
        doc.get("model_provider").and_then(toml::Value::as_str),
        Some(FYAGENT_CODEX_OFFICIAL_PROXY_PROVIDER_ID)
    );
    assert!(doc.get("experimental_bearer_token").is_none());
    assert!(
        doc.get("mcp_servers").is_some(),
        "unrelated config survives"
    );

    let provider = &doc["model_providers"][FYAGENT_CODEX_OFFICIAL_PROXY_PROVIDER_ID];
    assert_eq!(
        provider.get("base_url").and_then(toml::Value::as_str),
        Some("http://127.0.0.1:15721/v1")
    );
    assert_eq!(
        provider
            .get("requires_openai_auth")
            .and_then(toml::Value::as_bool),
        Some(true)
    );
    assert!(provider.get("supports_websockets").is_none());
    assert!(codex_config_has_official_proxy_route(&output));
}

#[test]
fn official_proxy_route_preserves_explicit_native_capabilities() {
    let input = format!(
        r#"model_provider = "custom"

[model_providers.custom]
name = "OpenAI"
requires_openai_auth = true
wire_api = "responses"
supports_websockets = true
http_headers = {{ "{CODEX_IMAGE_EXTENSION_HEADER}" = "{CODEX_IMAGE_EXTENSION_VALUE}", "X-Company-ID" = "not-projected" }}
"#
    );
    let output = apply_codex_official_proxy_route(&input, "http://127.0.0.1:15721/v1")
        .expect("apply official proxy route");
    let doc: toml::Value = toml::from_str(&output).expect("parse output");
    let provider = &doc["model_providers"][FYAGENT_CODEX_OFFICIAL_PROXY_PROVIDER_ID];

    assert_eq!(provider["supports_websockets"].as_bool(), Some(true));
    assert_eq!(
        provider["http_headers"][CODEX_IMAGE_EXTENSION_HEADER].as_str(),
        Some(CODEX_IMAGE_EXTENSION_VALUE)
    );
    assert!(provider["http_headers"].get("X-Company-ID").is_none());
}

#[test]
fn official_proxy_route_rejects_non_table_model_providers_without_panicking() {
    for input in [
        "model_providers = 3\n",
        "[[model_providers]]\nname = \"broken\"\n",
    ] {
        let result = apply_codex_official_proxy_route(input, "http://127.0.0.1:15721/v1");
        assert!(result.is_err());
    }
}

#[test]
fn official_proxy_route_normalizes_inline_tables_and_cleans_stale_placeholder() {
    let input = r#"model_provider = "rightcode"
model_providers = { rightcode = { name = "RightCode", experimental_bearer_token = "PROXY_MANAGED" } }
"#;
    let projected = apply_codex_official_proxy_route(input, "http://127.0.0.1:15721/v1")
        .expect("project inline provider table");
    let projected_doc: toml::Value = toml::from_str(&projected).expect("parse projected");
    assert!(projected_doc["model_providers"]["rightcode"]
        .get("experimental_bearer_token")
        .is_none());
    assert!(projected_doc["model_providers"]
        .get(FYAGENT_CODEX_OFFICIAL_PROXY_PROVIDER_ID)
        .is_some());
}

#[test]
fn unified_session_bucket_preserves_other_keys_and_explicit_routing() {
    let with_catalog = "model_catalog_json = \"fyagent-model-catalog.json\"\n";
    let injected = inject_codex_unified_session_bucket(with_catalog).expect("inject");
    assert!(injected.contains("model_catalog_json"));
    assert!(injected.contains("model_provider = \"custom\""));

    // 用户显式指定过 model_provider 的官方配置不被覆盖
    let explicit = "model_provider = \"openai_https\"\n";
    let unchanged = inject_codex_unified_session_bucket(explicit).expect("inject");
    assert_eq!(unchanged, explicit);
}

#[test]
fn unified_session_bucket_skips_conflicting_custom_table() {
    // 残留的非注入形态 custom 表：设置 model_provider 会把官方流量
    // 路由到表里的第三方端点，必须整体拒绝注入。
    let stale = r#"[model_providers.custom]
name = "Relay"
base_url = "https://relay.example/v1"
"#;
    let unchanged = inject_codex_unified_session_bucket(stale).expect("inject");
    assert_eq!(unchanged, stale);

    // 已是注入形态的 custom 表（如重复注入）则照常补上 model_provider
    let injected_once = inject_codex_unified_session_bucket("").expect("inject");
    let reinjected = inject_codex_unified_session_bucket(&injected_once).expect("re-inject");
    assert_eq!(reinjected, injected_once);
}

#[test]
fn unified_session_bucket_strip_round_trips_injection() {
    let injected = inject_codex_unified_session_bucket("").expect("inject");
    let stripped = strip_codex_unified_session_bucket(&injected).expect("strip");
    assert_eq!(stripped.trim(), "");

    let with_catalog = "model_catalog_json = \"fyagent-model-catalog.json\"\n";
    let injected = inject_codex_unified_session_bucket(with_catalog).expect("inject");
    let stripped = strip_codex_unified_session_bucket(&injected).expect("strip");
    assert_eq!(stripped, with_catalog);
}

#[test]
fn unified_session_bucket_strip_keeps_third_party_custom_entry() {
    // 第三方模板同样用 custom 路由，但条目带 base_url 等差异字段，
    // 形态不等于注入产物，必须原样保留。
    let third_party = r#"model_provider = "custom"

[model_providers.custom]
name = "Relay"
base_url = "https://relay.example/v1"
wire_api = "responses"
requires_openai_auth = true
"#;
    let untouched = strip_codex_unified_session_bucket(third_party).expect("strip");
    assert_eq!(untouched, third_party);
}

#[test]
fn unified_session_bucket_strip_from_settings_only_touches_config() {
    let injected = inject_codex_unified_session_bucket("").expect("inject");
    let mut settings = json!({
        "auth": { "tokens": { "access_token": "secret" } },
        "config": injected,
    });
    strip_codex_unified_session_bucket_from_settings(&mut settings).expect("strip settings");
    assert_eq!(
        settings
            .get("config")
            .and_then(|v| v.as_str())
            .map(str::trim),
        Some("")
    );
    assert!(settings.pointer("/auth/tokens/access_token").is_some());
}

#[test]
fn strip_mcp_servers_from_settings_removes_table_and_legacy_form() {
    let mut settings = json!({
        "auth": { "OPENAI_API_KEY": "sk-test" },
        "config": "# user comment\nmodel = \"gpt-5.5\"\n\n[mcp_servers.echo]\ntype = \"stdio\"\ncommand = \"echo\"\n\n[mcp.servers.legacy]\ncommand = \"noop\"\n",
    });
    strip_codex_mcp_servers_from_settings(&mut settings).expect("strip mcp");
    let config = settings
        .get("config")
        .and_then(|v| v.as_str())
        .expect("config text");
    assert!(!config.contains("mcp_servers"), "got: {config}");
    assert!(
        !config.contains("[mcp"),
        "legacy [mcp.servers] gone: {config}"
    );
    assert!(config.contains("# user comment"), "comments preserved");
    assert!(config.contains("model = \"gpt-5.5\""));
}

#[test]
fn strip_mcp_servers_from_settings_is_noop_without_mcp() {
    let original = "# comment\nmodel = \"gpt-5.5\"\n";
    let mut settings = json!({
        "auth": {},
        "config": original,
    });
    strip_codex_mcp_servers_from_settings(&mut settings).expect("strip mcp");
    assert_eq!(
        settings.get("config").and_then(|v| v.as_str()),
        Some(original),
        "config text must be byte-identical when nothing is stripped"
    );
}

#[test]
fn extract_base_url_prefers_active_provider_section() {
    let input = r#"model_provider = "azure"

[model_providers.azure]
base_url = "https://azure.example.com/v1"

[model_providers.other]
base_url = "https://other.example.com/v1"
"#;

    assert_eq!(
        extract_codex_base_url(input).as_deref(),
        Some("https://azure.example.com/v1")
    );
}

#[test]
fn extract_base_url_falls_back_to_top_level_only() {
    let top_level = r#"base_url = "https://top-level.example.com/v1""#;
    assert_eq!(
        extract_codex_base_url(top_level).as_deref(),
        Some("https://top-level.example.com/v1")
    );
}

// Mirrors the frontend extractCodexBaseUrl: a non-active provider section
// is never a credential source, whether the active provider points
// elsewhere (e.g. the built-in "openai") or none is selected at all.
#[test]
fn extract_base_url_ignores_non_active_provider_sections() {
    let mismatched = r#"model_provider = "openai"

[model_providers.custom]
base_url = "https://leftover.example.com/v1"
"#;
    assert_eq!(extract_codex_base_url(mismatched), None);

    let no_active = r#"[model_providers.any]
base_url = "https://single.example.com/v1"
"#;
    assert_eq!(extract_codex_base_url(no_active), None);
}
