use super::*;

#[test]
fn update_toml_field_reroutes_built_in_openai_via_top_level_knob() {
    // Codex 0.149 refuses any [model_providers.openai] table outright
    // (validate_reserved_model_provider_ids), so rewriting base_url for
    // the built-in provider must use the top-level openai_base_url knob.
    let input = "model_provider = \"openai\"\nmodel = \"gpt-5.4\"\n";
    let output = update_codex_toml_field(input, "base_url", "http://127.0.0.1:5000/v1")
        .expect("update base_url");
    assert!(
        !output.contains("[model_providers.openai]") && !output.contains("model_providers"),
        "no reserved provider table may be created; got:\n{output}"
    );
    assert!(
        output.contains("openai_base_url = \"http://127.0.0.1:5000/v1\""),
        "the reroute must use the top-level knob; got:\n{output}"
    );

    // Clearing the value removes the knob again.
    let cleared = update_codex_toml_field(&output, "base_url", "").expect("clear base_url");
    assert!(!cleared.contains("openai_base_url"));

    // wire_api is fixed by the CLI for built-ins — a no-op, not a table.
    let wire = update_codex_toml_field(input, "wire_api", "responses").expect("set wire_api");
    assert!(!wire.contains("model_providers"));
}

#[test]
fn bedrock_runtime_is_a_reserved_provider_id() {
    // `amazon-bedrock-runtime` is reserved by Codex 0.149; treating it as
    // custom would inject a token into a table whose `aws` config
    // hard-conflicts with it. Reserved IDs keep the top-level fallback.
    assert!(!is_custom_codex_model_provider_id("amazon-bedrock-runtime"));

    let input = r#"model_provider = "amazon-bedrock-runtime"
"#;
    let output = prepare_codex_provider_live_config(&json!({"OPENAI_API_KEY": "sk-test"}), input)
        .expect("prepare live config");
    let parsed: toml::Value = toml::from_str(&output).expect("parse output");
    assert!(
        parsed.get("model_providers").is_none(),
        "reserved provider tables should not be synthesized"
    );
}

#[test]
fn extract_bearer_uses_top_level_token_for_reserved_provider() {
    let input = r#"model_provider = "openai"
experimental_bearer_token = "top-level-key"

[model_providers.openai]
experimental_bearer_token = "stale-table-key"
"#;

    assert_eq!(
        extract_codex_experimental_bearer_token(input).as_deref(),
        Some("top-level-key")
    );
}

#[test]
fn should_not_restore_provider_token_for_oauth_only_template() {
    let oauth_template = json!({
        "auth": {
            "auth_mode": "chatgpt",
            "tokens": {
                "access_token": "oauth-access"
            }
        }
    });
    let api_key_template = json!({
        "auth": {
            "OPENAI_API_KEY": "sk-test"
        }
    });

    assert!(
        !should_restore_codex_provider_token_for_backfill(Some("custom"), &oauth_template),
        "OAuth-only templates should not backfill bearer tokens into OPENAI_API_KEY"
    );
    assert!(
        should_restore_codex_provider_token_for_backfill(Some("custom"), &api_key_template),
        "custom API-key providers should still restore provider bearer tokens"
    );
    assert!(
        !should_restore_codex_provider_token_for_backfill(Some("official"), &api_key_template),
        "official providers should never restore third-party bearer tokens"
    );
}

#[test]
fn prepare_provider_live_config_does_not_create_incomplete_provider_table() {
    let input = r#"model_provider = "vendor_x"
model = "gpt-5"
"#;

    let output = prepare_codex_provider_live_config(&json!({"OPENAI_API_KEY": "sk-test"}), input)
        .expect("prepare live config");
    let parsed: toml::Value = toml::from_str(&output).expect("parse output");

    assert_eq!(
        parsed
            .get("experimental_bearer_token")
            .and_then(|v| v.as_str()),
        Some("sk-test")
    );
    assert!(
        parsed.get("model_providers").is_none(),
        "missing provider tables should not be synthesized without endpoint fields"
    );
}

#[test]
fn prepare_provider_live_config_preserves_custom_provider_id() {
    let input = r#"model_provider = "vendor_alpha"
model = "gpt-5.4"
profile = "work"

[model_providers.vendor_alpha]
name = "Vendor Alpha"
base_url = "https://alpha.example/v1"
wire_api = "responses"

[profiles.work]
model_provider = "vendor_alpha"
model = "gpt-5.4"
"#;

    let result = prepare_codex_provider_live_config(&json!({"OPENAI_API_KEY": "sk-test"}), input)
        .expect("prepare live config");
    let parsed: toml::Value = toml::from_str(&result).unwrap();

    assert_eq!(
        parsed.get("model_provider").and_then(|v| v.as_str()),
        Some("vendor_alpha")
    );
    assert!(
        parsed
            .get("model_providers")
            .and_then(|v| v.get("custom"))
            .is_none(),
        "provider writes should not force custom provider ids"
    );
    assert_eq!(
        parsed
            .get("model_providers")
            .and_then(|v| v.get("vendor_alpha"))
            .and_then(|v| v.get("experimental_bearer_token"))
            .and_then(|v| v.as_str()),
        Some("sk-test")
    );
    assert_eq!(
        parsed
            .get("profiles")
            .and_then(|v| v.get("work"))
            .and_then(|v| v.get("model_provider"))
            .and_then(|v| v.as_str()),
        Some("vendor_alpha"),
        "profile provider references should be preserved"
    );
}

#[test]
fn backfill_preserves_live_model_provider_id() {
    let mut live_settings = json!({
        "auth": {},
        "config": r#"model_provider = "vendor_beta"

[model_providers.vendor_beta]
name = "Vendor Beta"
base_url = "https://beta.example/v1"
wire_api = "responses"
"#,
    });
    let template_settings = json!({
        "auth": {},
        "config": r#"model_provider = "custom"

[model_providers.custom]
name = "Custom"
base_url = "https://custom.example/v1"
wire_api = "responses"
"#,
    });

    restore_codex_settings_for_backfill(&mut live_settings, &template_settings, false).unwrap();
    let config = live_settings.get("config").and_then(Value::as_str).unwrap();
    let parsed: toml::Value = toml::from_str(config).unwrap();

    assert_eq!(
        parsed.get("model_provider").and_then(|v| v.as_str()),
        Some("vendor_beta")
    );
    assert!(
        parsed
            .get("model_providers")
            .and_then(|v| v.get("vendor_beta"))
            .is_some(),
        "backfill should not rewrite user-selected provider tables"
    );
}

#[test]
fn base_url_writes_into_correct_model_provider_section() {
    let input = r#"model_provider = "any"
model = "gpt-5.1-codex"

[model_providers.any]
name = "any"
wire_api = "responses"
"#;

    let result = update_codex_toml_field(input, "base_url", "https://example.com/v1").unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();

    let base_url = parsed
        .get("model_providers")
        .and_then(|v| v.get("any"))
        .and_then(|v| v.get("base_url"))
        .and_then(|v| v.as_str())
        .expect("base_url should be in model_providers.any");
    assert_eq!(base_url, "https://example.com/v1");

    // Should NOT have top-level base_url
    assert!(parsed.get("base_url").is_none());

    // wire_api preserved
    let wire_api = parsed
        .get("model_providers")
        .and_then(|v| v.get("any"))
        .and_then(|v| v.get("wire_api"))
        .and_then(|v| v.as_str());
    assert_eq!(wire_api, Some("responses"));
}

#[test]
fn wire_api_writes_into_correct_model_provider_section() {
    let input = r#"model_provider = "chat_only"
model = "gpt-5.1-codex"

[model_providers.chat_only]
name = "Chat Only"
base_url = "https://example.com/v1"
wire_api = "chat"
"#;

    let result = update_codex_toml_field(input, "wire_api", "responses").unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();

    let provider = parsed
        .get("model_providers")
        .and_then(|v| v.get("chat_only"))
        .expect("model_providers.chat_only should exist");

    assert_eq!(
        provider.get("wire_api").and_then(|v| v.as_str()),
        Some("responses")
    );
    assert_eq!(
        provider.get("base_url").and_then(|v| v.as_str()),
        Some("https://example.com/v1")
    );
    assert!(parsed.get("wire_api").is_none());
}

#[test]
fn base_url_creates_section_when_missing() {
    let input = r#"model_provider = "custom"
model = "gpt-4"
"#;

    let result = update_codex_toml_field(input, "base_url", "https://custom.api/v1").unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();

    let base_url = parsed
        .get("model_providers")
        .and_then(|v| v.get("custom"))
        .and_then(|v| v.get("base_url"))
        .and_then(|v| v.as_str())
        .expect("should create section and set base_url");
    assert_eq!(base_url, "https://custom.api/v1");
}

#[test]
fn base_url_uses_openai_override_without_model_provider() {
    let input = r#"model = "gpt-4"
"#;

    let result = update_codex_toml_field(input, "base_url", "https://fallback.api/v1").unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();

    let base_url = parsed
        .get("openai_base_url")
        .and_then(|v| v.as_str())
        .expect("should set the built-in provider's URL override");
    assert_eq!(base_url, "https://fallback.api/v1");
    assert!(parsed.get("base_url").is_none());
    let responses = update_codex_toml_field(&result, "wire_api", "responses").unwrap();
    assert_eq!(responses, result);
    let cleared = update_codex_toml_field(&result, "base_url", "").unwrap();
    assert_eq!(
        toml::from_str::<toml::Value>(&cleared).unwrap(),
        toml::from_str::<toml::Value>(input).unwrap()
    );
}

#[test]
fn base_url_writes_into_inline_table_provider_section() {
    // inline table 是合法 TOML，但 as_table_mut() 对它返回 None。旧代码会因此
    // 掉进「写顶层字段」的 fallback：用户改的 base_url 落在错误层级，
    // Codex 读不到，且界面毫无提示。
    let input = r#"model_provider = "any"
model_providers = { any = { name = "any", base_url = "https://old.api/v1", wire_api = "responses" } }
"#;

    let result = update_codex_toml_field(input, "base_url", "https://new.api/v1").unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();

    assert_eq!(
        parsed["model_providers"]["any"]["base_url"].as_str(),
        Some("https://new.api/v1"),
        "must update the provider section, not a top-level field"
    );
    assert!(
        parsed.get("base_url").is_none(),
        "must not leak a top-level base_url fallback"
    );
    assert_eq!(
        parsed["model_providers"]["any"]["wire_api"].as_str(),
        Some("responses"),
        "sibling fields must survive"
    );
}

#[test]
fn clearing_base_url_removes_only_from_correct_section() {
    let input = r#"model_provider = "any"

[model_providers.any]
name = "any"
base_url = "https://old.api/v1"
wire_api = "responses"

[mcp_servers.context7]
command = "npx"
"#;

    let result = update_codex_toml_field(input, "base_url", "").unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();

    // base_url removed from model_providers.any
    let any_section = parsed
        .get("model_providers")
        .and_then(|v| v.get("any"))
        .expect("model_providers.any should exist");
    assert!(any_section.get("base_url").is_none());

    // wire_api preserved
    assert_eq!(
        any_section.get("wire_api").and_then(|v| v.as_str()),
        Some("responses")
    );

    // mcp_servers untouched
    assert!(parsed.get("mcp_servers").is_some());
}

#[test]
fn model_field_operates_on_top_level() {
    let input = r#"model_provider = "any"
model = "gpt-4"

[model_providers.any]
name = "any"
"#;

    let result = update_codex_toml_field(input, "model", "gpt-5").unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();
    assert_eq!(parsed.get("model").and_then(|v| v.as_str()), Some("gpt-5"));

    // Clear model
    let result2 = update_codex_toml_field(&result, "model", "").unwrap();
    let parsed2: toml::Value = toml::from_str(&result2).unwrap();
    assert!(parsed2.get("model").is_none());
}

#[test]
fn preserves_comments_and_whitespace() {
    let input = r#"# My Codex config
model_provider = "any"
model = "gpt-4"

# Provider section
[model_providers.any]
name = "any"
base_url = "https://old.api/v1"
"#;

    let result = update_codex_toml_field(input, "base_url", "https://new.api/v1").unwrap();

    // Comments should be preserved
    assert!(result.contains("# My Codex config"));
    assert!(result.contains("# Provider section"));
}

#[test]
fn does_not_misplace_when_profiles_section_follows() {
    let input = r#"model_provider = "any"

[model_providers.any]
name = "any"
base_url = "https://old.api/v1"

[profiles.default]
model = "gpt-4"
"#;

    let result = update_codex_toml_field(input, "base_url", "https://new.api/v1").unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();

    // base_url in correct section
    let base_url = parsed
        .get("model_providers")
        .and_then(|v| v.get("any"))
        .and_then(|v| v.get("base_url"))
        .and_then(|v| v.as_str());
    assert_eq!(base_url, Some("https://new.api/v1"));

    // profiles section untouched
    let profile_model = parsed
        .get("profiles")
        .and_then(|v| v.get("default"))
        .and_then(|v| v.get("model"))
        .and_then(|v| v.as_str());
    assert_eq!(profile_model, Some("gpt-4"));
}

#[test]
fn quick_setup515_preserves_inline_comments_when_patching_approved_fields() {
    let old = r#"model_provider = 'custom' # target
model = 'old' # UI hint
[model_providers.custom]
name = 'Original' # local label
base_url = 'https://old.test/v1' # local route
wire_api = 'responses' # protocol
"#;
    let desired = r#"model_provider = "custom"
model = "new"
[model_providers.custom]
name = "New"
base_url = "https://new.test/v1"
wire_api = "responses"
"#;
    let written = patch_codex_quick_setup_live_config(old, desired).unwrap();
    let actual: toml::Value = toml::from_str(&written).unwrap();
    assert_eq!(actual, toml::from_str::<toml::Value>(desired).unwrap());
    for comment in [
        "# UI hint",
        "# local route",
        "# local label",
        "# protocol",
        "# target",
    ] {
        assert_eq!(written.matches(comment).count(), 1, "lost {comment}");
    }
}
