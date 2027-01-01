#![cfg(test)]
use super::*;

// ---- sanitize_hermes_provider_keys tests ----

#[test]
fn sanitize_rewrites_camel_case_aliases() {
    let mut v = serde_json::json!({
        "name": "test",
        "baseUrl": "https://api.example.com",
        "apiKey": "sk-123",
        "apiMode": "chat_completions",
        "maxTokens": 8192,
        "contextLength": 200000,
    });
    sanitize_hermes_provider_keys(&mut v);
    let obj = v.as_object().unwrap();
    assert_eq!(obj.get("base_url").unwrap(), "https://api.example.com");
    assert_eq!(obj.get("api_key").unwrap(), "sk-123");
    assert_eq!(obj.get("api_mode").unwrap(), "chat_completions");
    assert_eq!(obj.get("max_tokens").unwrap(), 8192);
    assert_eq!(obj.get("context_length").unwrap(), 200000);
    assert!(obj.get("baseUrl").is_none());
    assert!(obj.get("apiKey").is_none());
}

#[test]
fn sanitize_drops_stale_duplicate_when_snake_case_exists() {
    let mut v = serde_json::json!({
        "baseUrl": "https://old.example.com",
        "base_url": "https://new.example.com",
    });
    sanitize_hermes_provider_keys(&mut v);
    let obj = v.as_object().unwrap();
    // snake_case wins; stale camelCase is dropped
    assert_eq!(obj.get("base_url").unwrap(), "https://new.example.com");
    assert!(obj.get("baseUrl").is_none());
}

#[test]
fn sanitize_drops_legacy_api_field() {
    let mut v = serde_json::json!({
        "base_url": "https://api.example.com",
        "api": "openai-completions",
    });
    sanitize_hermes_provider_keys(&mut v);
    let obj = v.as_object().unwrap();
    assert!(obj.get("api").is_none(), "legacy 'api' key must be removed");
    assert!(obj.get("base_url").is_some());
}

#[test]
fn sanitize_preserves_unknown_fields() {
    let mut v = serde_json::json!({
        "base_url": "https://api.example.com",
        "request_timeout_seconds": 300,
        "rate_limit_delay": 1.5,
    });
    sanitize_hermes_provider_keys(&mut v);
    let obj = v.as_object().unwrap();
    // Forward-compat: Hermes' own new fields pass through untouched
    assert_eq!(obj.get("request_timeout_seconds").unwrap(), 300);
    assert_eq!(obj.get("rate_limit_delay").unwrap(), 1.5);
}

#[test]
fn sanitize_noop_on_non_object() {
    let mut v = serde_json::json!(["not", "an", "object"]);
    sanitize_hermes_provider_keys(&mut v);
    assert!(v.is_array());
}

// ---- find_yaml_section_range tests ----

#[test]
fn find_section_in_multi_section_yaml() {
    let yaml = "\
model:
  default: gpt-4
  provider: openai
agent:
  max_turns: 10
custom_providers:
  - name: foo
";
    let (start, end) = find_yaml_section_range(yaml, "agent").unwrap();
    let section = &yaml[start..end];
    assert!(section.starts_with("agent:"));
    assert!(section.contains("max_turns"));
    assert!(!section.contains("custom_providers"));
}

#[test]
fn find_section_at_end_of_file() {
    let yaml = "\
model:
  default: gpt-4
agent:
  max_turns: 10
";
    let (start, end) = find_yaml_section_range(yaml, "agent").unwrap();
    let section = &yaml[start..end];
    assert!(section.starts_with("agent:"));
    assert!(section.contains("max_turns"));
    assert_eq!(end, yaml.len());
}

#[test]
fn find_section_not_found() {
    let yaml = "\
model:
  default: gpt-4
";
    assert!(find_yaml_section_range(yaml, "agent").is_none());
}

#[test]
fn find_section_with_comments_between() {
    let yaml = "\
model:
  default: gpt-4

# This is a comment
  # indented comment

agent:
  max_turns: 10
";
    // model section should span from start to "agent:"
    let (start, end) = find_yaml_section_range(yaml, "model").unwrap();
    let section = &yaml[start..end];
    assert!(section.starts_with("model:"));
    // Comments and blank lines between sections are included in the prior section
    assert!(section.contains("# This is a comment"));
}

#[test]
fn find_section_with_empty_lines() {
    let yaml = "\
model:
  default: gpt-4

agent:
  max_turns: 10
";
    let (start, end) = find_yaml_section_range(yaml, "model").unwrap();
    let section = &yaml[start..end];
    assert!(section.starts_with("model:"));
    // Empty lines don't terminate a section
    assert!(section.contains('\n'));
}

#[test]
fn find_section_does_not_match_substring_key() {
    let yaml = "\
model_extra:
  foo: bar
model:
  default: gpt-4
";
    let (start, _end) = find_yaml_section_range(yaml, "model").unwrap();
    let section = &yaml[start..];
    // Should match "model:", not "model_extra:"
    assert!(section.starts_with("model:"));
    assert!(!section.starts_with("model_extra:"));
}

#[test]
fn find_section_handles_crlf() {
    // Regression for #3633: CRLF line endings must not hide sections.
    let yaml = "model:\r\n  default: gpt-4\r\nagent:\r\n  max_turns: 10\r\n";
    let (start, end) = find_yaml_section_range(yaml, "model").unwrap();
    let section = &yaml[start..end];
    assert!(section.starts_with("model:"));
    assert!(section.contains("default: gpt-4"));
    assert!(!section.contains("agent:"));
}

// ---- deduplicate_top_level_keys tests ----

#[test]
fn dedup_keeps_last_occurrence() {
    // Duplicates come from replace-degraded-to-append, so the last block
    // is the newest data and must win (PyYAML last-wins, like Hermes).
    let yaml = "\
model:
  default: gpt-4
agent:
  max_turns: 10
model:
  default: claude-opus-4-8
";
    let result = deduplicate_top_level_keys(yaml);
    assert_eq!(
        result.lines().filter(|l| *l == "model:").count(),
        1,
        "duplicate model: section was not removed"
    );
    assert!(result.contains("claude-opus-4-8"));
    assert!(!result.contains("gpt-4"));
    assert!(result.contains("max_turns"));
}

#[test]
fn dedup_handles_crlf() {
    let yaml = "model:\r\n  default: gpt-4\r\nagent:\r\n  max_turns: 10\r\nmodel:\r\n  default: claude\r\n";
    let result = deduplicate_top_level_keys(yaml);
    assert_eq!(result.lines().filter(|l| l.trim() == "model:").count(), 1);
    assert!(result.contains("default: claude"));
    assert!(!result.contains("gpt-4"));
}

#[test]
fn dedup_is_identity_without_duplicates() {
    let yaml = "\
# Hermes config
model:
  default: gpt-4

agent:
  max_turns: 10
";
    assert_eq!(deduplicate_top_level_keys(yaml), yaml);
}

#[test]
fn dedup_result_parses_with_last_value() {
    // End-to-end: a config that serde_yaml rejects today must parse after
    // healing, and expose the newest (last) value.
    let yaml = "\
custom_providers:
  - name: old-provider
model:
  default: gpt-4
custom_providers:
  - name: old-provider
  - name: new-provider
";
    let healed = deduplicate_top_level_keys(yaml);
    let value: serde_yaml::Value = serde_yaml::from_str(&healed).unwrap();
    let providers = value
        .get("custom_providers")
        .unwrap()
        .as_sequence()
        .unwrap();
    assert_eq!(providers.len(), 2);
    assert_eq!(
        providers[1].get("name").unwrap().as_str().unwrap(),
        "new-provider"
    );
}

// ---- remove_all_sections tests ----

#[test]
fn remove_all_sections_strips_every_occurrence() {
    let yaml = "\
model:
  default: gpt-4
agent:
  max_turns: 10
model:
  default: claude
model:
  default: gemini
";
    let result = remove_all_sections(yaml, "model");
    assert!(!result.contains("model:"));
    assert!(result.contains("agent:"));
    assert!(result.contains("max_turns"));
}

// ---- replace_yaml_section tests ----

#[test]
fn replace_existing_section() {
    let yaml = "\
model:
  default: gpt-4
  provider: openai
agent:
  max_turns: 10
";
    let new_model = serde_yaml::Value::Mapping({
        let mut m = serde_yaml::Mapping::new();
        m.insert(
            serde_yaml::Value::String("default".to_string()),
            serde_yaml::Value::String("claude-opus-4-8".to_string()),
        );
        m.insert(
            serde_yaml::Value::String("provider".to_string()),
            serde_yaml::Value::String("anthropic".to_string()),
        );
        m
    });

    let result = replace_yaml_section(yaml, "model", &new_model).unwrap();
    // The result should still contain the agent section
    assert!(result.contains("agent:"));
    assert!(result.contains("max_turns"));
    // And the model section should be updated
    assert!(result.contains("claude-opus-4-8"));
    assert!(result.contains("anthropic"));
    assert!(!result.contains("gpt-4"));
    assert!(!result.contains("openai"));
}

#[test]
fn replace_section_in_crlf_config_replaces_in_place() {
    // Regression for #3633: on CRLF configs every "replace" used to
    // degrade into an append, piling up duplicate sections.
    let yaml = "model:\r\n  default: gpt-4\r\nagent:\r\n  max_turns: 10\r\n";
    let new_model = serde_yaml::Value::Mapping({
        let mut m = serde_yaml::Mapping::new();
        m.insert(
            serde_yaml::Value::String("default".to_string()),
            serde_yaml::Value::String("claude-opus-4-8".to_string()),
        );
        m
    });

    let result = replace_yaml_section(yaml, "model", &new_model).unwrap();
    assert_eq!(
        result.lines().filter(|l| l.trim() == "model:").count(),
        1,
        "model: must be replaced in place, not appended"
    );
    assert!(result.contains("claude-opus-4-8"));
    assert!(!result.contains("gpt-4"));
    assert!(result.contains("max_turns"));
}

#[test]
fn replace_section_removes_residual_duplicates() {
    // A config already broken by the append bug: replacing the section
    // must also clean the stale duplicate copies after it.
    let yaml = "\
model:
  default: gpt-4
agent:
  max_turns: 10
model:
  default: stale-copy
";
    let new_model = serde_yaml::Value::Mapping({
        let mut m = serde_yaml::Mapping::new();
        m.insert(
            serde_yaml::Value::String("default".to_string()),
            serde_yaml::Value::String("claude-opus-4-8".to_string()),
        );
        m
    });

    let result = replace_yaml_section(yaml, "model", &new_model).unwrap();
    assert_eq!(result.lines().filter(|l| *l == "model:").count(), 1);
    assert!(result.contains("claude-opus-4-8"));
    assert!(!result.contains("stale-copy"));
    assert!(result.contains("agent:"));
    // The healed output must be valid YAML again
    let parsed: Result<serde_yaml::Value, _> = serde_yaml::from_str(&result);
    assert!(parsed.is_ok());
}

#[test]
fn append_new_section() {
    let yaml = "\
model:
  default: gpt-4
";
    let new_agent = serde_yaml::Value::Mapping({
        let mut m = serde_yaml::Mapping::new();
        m.insert(
            serde_yaml::Value::String("max_turns".to_string()),
            serde_yaml::Value::Number(serde_yaml::Number::from(50)),
        );
        m
    });

    let result = replace_yaml_section(yaml, "agent", &new_agent).unwrap();
    assert!(result.contains("model:"));
    assert!(result.contains("gpt-4"));
    assert!(result.contains("agent:"));
    assert!(result.contains("max_turns: 50"));
}

#[test]
fn replace_section_in_empty_file() {
    let yaml = "";
    let new_model = serde_yaml::Value::Mapping({
        let mut m = serde_yaml::Mapping::new();
        m.insert(
            serde_yaml::Value::String("default".to_string()),
            serde_yaml::Value::String("gpt-4".to_string()),
        );
        m
    });

    let result = replace_yaml_section(yaml, "model", &new_model).unwrap();
    assert!(result.contains("model:"));
    assert!(result.contains("gpt-4"));
    assert!(result.ends_with('\n'));
}

// ---- Provider CRUD via mock config ----

#[test]
#[serial]
fn provider_crud_roundtrip() {
    with_test_home(|| {
        // Initially no providers
        let providers = get_providers().unwrap();
        assert!(providers.is_empty());

        // Add a provider
        let config = serde_json::json!({
            "base_url": "https://openrouter.ai/api/v1",
            "api_key": "sk-or-test"
        });
        set_provider("openrouter", config).unwrap();

        let providers = get_providers().unwrap();
        assert_eq!(providers.len(), 1);
        assert!(providers.contains_key("openrouter"));

        let provider = get_provider("openrouter").unwrap().unwrap();
        assert_eq!(provider["base_url"], "https://openrouter.ai/api/v1");
        assert_eq!(provider["name"], "openrouter");

        // Update the provider
        let config2 = serde_json::json!({
            "base_url": "https://openrouter.ai/api/v2",
            "api_key": "sk-or-updated"
        });
        set_provider("openrouter", config2).unwrap();

        let provider = get_provider("openrouter").unwrap().unwrap();
        assert_eq!(provider["base_url"], "https://openrouter.ai/api/v2");

        // Remove the provider
        remove_provider("openrouter").unwrap();
        let providers = get_providers().unwrap();
        assert!(providers.is_empty());
    });
}

#[test]
#[serial]
fn set_provider_preserves_unknown_fields_on_update() {
    // Hermes keeps adding provider-level fields (e.g.
    // `request_timeout_seconds`, `key_env`). Users may set those via
    // Hermes Web UI; a later FyAgent edit must not strip them — set_provider
    // carries over any existing on-disk fields that the UI payload didn't
    // submit.
    with_test_home(|| {
        let yaml = "\
custom_providers:
  - name: acme
    base_url: https://old.example.com
    api_key: sk-old
    request_timeout_seconds: 300
    key_env: ACME_API_KEY
";
        let config_path = get_hermes_config_path();
        fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        fs::write(&config_path, yaml).unwrap();

        let update = serde_json::json!({
            "base_url": "https://new.example.com",
            "api_key": "sk-new"
        });
        set_provider("acme", update).unwrap();

        let provider = get_provider("acme").unwrap().unwrap();
        assert_eq!(provider["base_url"], "https://new.example.com");
        assert_eq!(provider["api_key"], "sk-new");
        assert_eq!(provider["request_timeout_seconds"], 300);
        assert_eq!(provider["key_env"], "ACME_API_KEY");
    });
}

#[test]
#[serial]
fn get_providers_surfaces_providers_dict_as_read_only() {
    with_test_home(|| {
        let yaml = "\
_config_version: 19
custom_providers:
  - name: mine
    base_url: https://mine.example.com
    api_key: sk-mine
providers:
  anthropic:
    base_url: https://api.anthropic.com
    api_key: sk-ant
    model: claude-opus-4.6
  ollama-local:
    base_url: http://localhost:11434/v1
    request_timeout_seconds: 300
";
        let config_path = get_hermes_config_path();
        fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        fs::write(&config_path, yaml).unwrap();

        let providers = get_providers().unwrap();
        assert_eq!(providers.len(), 3);

        let mine = providers.get("mine").unwrap();
        assert_eq!(mine[PROVIDER_SOURCE_FIELD], PROVIDER_SOURCE_CUSTOM_LIST);

        let anthropic = providers.get("anthropic").unwrap();
        assert_eq!(anthropic[PROVIDER_SOURCE_FIELD], PROVIDER_SOURCE_DICT);
        assert_eq!(anthropic["provider_key"], "anthropic");
        assert_eq!(anthropic["base_url"], "https://api.anthropic.com");

        let ollama = providers.get("ollama-local").unwrap();
        assert_eq!(ollama[PROVIDER_SOURCE_FIELD], PROVIDER_SOURCE_DICT);
        // Forward-compat fields from the dict pass through untouched
        assert_eq!(ollama["request_timeout_seconds"], 300);
    });
}

#[test]
#[serial]
fn get_providers_list_wins_on_name_collision() {
    with_test_home(|| {
        let yaml = "\
_config_version: 19
custom_providers:
  - name: shared
    base_url: https://writable.example.com
providers:
  shared:
    base_url: https://overlay.example.com
";
        let config_path = get_hermes_config_path();
        fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        fs::write(&config_path, yaml).unwrap();

        let providers = get_providers().unwrap();
        assert_eq!(providers.len(), 1);
        let shared = providers.get("shared").unwrap();
        assert_eq!(shared["base_url"], "https://writable.example.com");
        assert_eq!(shared[PROVIDER_SOURCE_FIELD], PROVIDER_SOURCE_CUSTOM_LIST);
    });
}

#[test]
#[serial]
fn set_provider_rejects_dict_only_entries() {
    with_test_home(|| {
        let yaml = "\
_config_version: 19
providers:
  anthropic:
    base_url: https://api.anthropic.com
    model: claude-opus-4.6
";
        let config_path = get_hermes_config_path();
        fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        fs::write(&config_path, yaml).unwrap();

        let update = serde_json::json!({ "base_url": "https://hacked.example.com" });
        let err = set_provider("anthropic", update).unwrap_err();
        assert!(
            format!("{err}").contains("providers:"),
            "error message should point user at providers dict: {err}"
        );
    });
}

#[test]
#[serial]
fn remove_provider_rejects_dict_only_entries() {
    with_test_home(|| {
        let yaml = "\
_config_version: 19
providers:
  anthropic:
    base_url: https://api.anthropic.com
";
        let config_path = get_hermes_config_path();
        fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        fs::write(&config_path, yaml).unwrap();

        assert!(remove_provider("anthropic").is_err());
    });
}

#[test]
fn sanitize_strips_ui_only_markers() {
    let mut v = serde_json::json!({
        "base_url": "https://api.example.com",
        "_cc_source": "providers_dict",
        "provider_key": "anthropic",
    });
    sanitize_hermes_provider_keys(&mut v);
    let obj = v.as_object().unwrap();
    assert!(obj.get("_cc_source").is_none());
    assert!(obj.get("provider_key").is_none());
    assert!(obj.get("base_url").is_some());
}

#[test]
#[serial]
fn get_providers_heals_legacy_camel_case_on_read() {
    // A DB may still hold records from older DeepLink imports that wrote
    // camelCase fields into `settings_config`. The read path must surface
    // them in Hermes' native snake_case so UI editors aren't lying to users.
    with_test_home(|| {
        let yaml = "\
custom_providers:
  - name: legacy
    baseUrl: https://legacy.example.com
    apiKey: sk-legacy
    apiMode: chat_completions
    api: openai-completions
";
        let config_path = get_hermes_config_path();
        fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        fs::write(&config_path, yaml).unwrap();

        let provider = get_provider("legacy").unwrap().unwrap();
        assert_eq!(provider["base_url"], "https://legacy.example.com");
        assert_eq!(provider["api_key"], "sk-legacy");
        assert_eq!(provider["api_mode"], "chat_completions");
        assert!(provider.get("baseUrl").is_none());
        assert!(provider.get("apiKey").is_none());
        assert!(provider.get("api").is_none());
    });
}

// ---- Model config tests ----

#[test]
#[serial]
fn model_config_roundtrip() {
    with_test_home(|| {
        // Initially none
        assert!(get_model_config().unwrap().is_none());

        let model = HermesModelConfig {
            default: Some("anthropic/claude-opus-4-8".to_string()),
            provider: Some("openrouter".to_string()),
            base_url: Some("https://openrouter.ai/api/v1".to_string()),
            context_length: Some(200000),
            max_tokens: None,
            extra: HashMap::new(),
        };
        set_model_config(&model).unwrap();

        let read_model = get_model_config().unwrap().unwrap();
        assert_eq!(
            read_model.default.as_deref(),
            Some("anthropic/claude-opus-4-8")
        );
        assert_eq!(read_model.provider.as_deref(), Some("openrouter"));
        assert_eq!(read_model.context_length, Some(200000));
    });
}

// ---- yaml_to_json / json_to_yaml ----

#[test]
fn yaml_json_conversion_roundtrip() {
    let json = serde_json::json!({
        "name": "test",
        "count": 42,
        "nested": {
            "flag": true
        }
    });
    let yaml = json_to_yaml(&json).unwrap();
    let back = yaml_to_json(&yaml).unwrap();
    assert_eq!(json, back);
}

// ---- models array ↔ dict transforms ----

#[test]
fn models_array_to_dict_strips_id_and_preserves_order() {
    let arr = vec![
        serde_json::json!({ "id": "foo", "context_length": 100 }),
        serde_json::json!({ "id": "bar", "max_tokens": 2000 }),
        serde_json::json!({ "id": "baz" }),
    ];
    let dict = models_array_to_dict(arr);
    let obj = dict.as_object().unwrap();
    let keys: Vec<&String> = obj.keys().collect();
    assert_eq!(keys, vec!["foo", "bar", "baz"]);
    assert_eq!(obj["foo"]["context_length"], 100);
    assert_eq!(obj["bar"]["max_tokens"], 2000);
    assert!(obj["baz"].as_object().unwrap().is_empty());
    // id must not leak into values
    assert!(obj["foo"].get("id").is_none());
}

#[test]
fn models_array_to_dict_drops_empty_and_missing_ids() {
    let arr = vec![
        serde_json::json!({ "id": "", "context_length": 1 }),
        serde_json::json!({ "id": "   ", "context_length": 2 }),
        serde_json::json!({ "context_length": 3 }),
        serde_json::json!({ "id": "kept" }),
    ];
    let dict = models_array_to_dict(arr);
    let obj = dict.as_object().unwrap();
    assert_eq!(obj.len(), 1);
    assert!(obj.contains_key("kept"));
}

#[test]
fn models_dict_to_array_reinjects_id_and_preserves_order() {
    let mut map = serde_json::Map::new();
    map.insert(
        "alpha".to_string(),
        serde_json::json!({ "context_length": 10 }),
    );
    map.insert("beta".to_string(), serde_json::json!({ "max_tokens": 20 }));
    map.insert("gamma".to_string(), serde_json::Value::Null);
    let arr = models_dict_to_array(map);
    let list = arr.as_array().unwrap();
    assert_eq!(list.len(), 3);
    assert_eq!(list[0]["id"], "alpha");
    assert_eq!(list[0]["context_length"], 10);
    assert_eq!(list[1]["id"], "beta");
    assert_eq!(list[2]["id"], "gamma");
}

#[test]
#[serial]
fn provider_with_models_array_writes_dict_to_yaml() {
    with_test_home(|| {
        let config = serde_json::json!({
            "base_url": "https://api.example.com/v1",
            "api_key": "sk-test",
            "api_mode": "chat_completions",
            "models": [
                { "id": "model-a", "context_length": 200000, "max_tokens": 32000 },
                { "id": "model-b", "context_length": 100000 },
            ]
        });
        set_provider("demo", config).unwrap();

        // Read raw YAML to verify the on-disk shape is a sequence under `custom_providers:`.
        let raw = fs::read_to_string(get_hermes_config_path()).unwrap();
        let yaml: serde_yaml::Value = serde_yaml::from_str(&raw).unwrap();
        let providers = yaml
            .get("custom_providers")
            .and_then(|v| v.as_sequence())
            .unwrap();
        let provider = &providers[0];
        assert_eq!(
            provider.get("name").and_then(|v| v.as_str()),
            Some("demo"),
            "entry should carry a name field"
        );
        assert_eq!(
            provider.get("model").and_then(|v| v.as_str()),
            Some("model-a"),
            "entry should carry a singular `model:` field set to the first model id \
                 so Hermes runtime/picker reads it"
        );
        let models = provider.get("models").and_then(|v| v.as_mapping()).unwrap();
        assert_eq!(models.len(), 2);
        assert!(models.contains_key(serde_yaml::Value::String("model-a".into())));
        assert!(models.contains_key(serde_yaml::Value::String("model-b".into())));
        let model_a = models
            .get(serde_yaml::Value::String("model-a".into()))
            .unwrap();
        assert_eq!(
            model_a
                .get("context_length")
                .and_then(|v| v.as_u64())
                .unwrap(),
            200000
        );
        // id should not leak into each model value
        assert!(model_a.get("id").is_none());
    });
}
