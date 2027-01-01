#![cfg(test)]
use super::*;

#[test]
fn explicit_common_config_flag_overrides_legacy_subset_detection() {
    let mut provider = Provider::with_id(
        "claude-test".to_string(),
        "Claude Test".to_string(),
        json!({
            "includeCoAuthoredBy": false
        }),
        None,
    );
    provider.meta = Some(crate::provider::ProviderMeta {
        common_config_enabled: Some(false),
        ..Default::default()
    });

    assert!(
        !provider_uses_common_config(
            &AppType::Claude,
            &provider,
            Some(r#"{ "includeCoAuthoredBy": false }"#),
        ),
        "explicit false should win over legacy subset detection"
    );
}

#[test]
fn claude_common_config_array_subset_detection_and_strip_preserve_extra_items() {
    let settings = json!({
        "allowedTools": ["tool1", "tool2"]
    });
    let snippet = r#"{
  "allowedTools": ["tool1"]
}"#;

    assert!(
        settings_contain_common_config(&AppType::Claude, &settings, snippet),
        "array subset should be detected for legacy providers"
    );

    let stripped =
        remove_common_config_from_settings(&AppType::Claude, &settings, snippet).unwrap();
    assert_eq!(
        stripped,
        json!({
            "allowedTools": ["tool2"]
        })
    );
}

#[test]
fn codex_common_config_array_subset_detection_and_strip_preserve_extra_items() {
    let settings = json!({
        "auth": {},
        "config": "allowed_tools = [\"tool1\", \"tool2\"]\n"
    });
    let snippet = "allowed_tools = [\"tool1\"]\n";

    assert!(
        settings_contain_common_config(&AppType::Codex, &settings, snippet),
        "TOML array subset should be detected for legacy providers"
    );

    let stripped = remove_common_config_from_settings(&AppType::Codex, &settings, snippet).unwrap();
    assert_eq!(stripped["auth"], json!({}));
    let stripped_config = stripped["config"].as_str().unwrap_or_default();
    let parsed = stripped_config
        .parse::<DocumentMut>()
        .expect("stripped codex config should remain valid TOML");
    let allowed_tools = parsed["allowed_tools"]
        .as_array()
        .expect("allowed_tools should remain an array");
    let values: Vec<&str> = allowed_tools
        .iter()
        .map(|value| value.as_str().expect("tool id should be string"))
        .collect();
    assert_eq!(values, vec!["tool2"]);
}

#[test]
fn codex_switch_backfill_preserves_stored_model_catalog_when_live_lacks_it() {
    // Reproduces the data-loss bug: switching away from a Codex provider
    // backfills the outgoing provider from Live, but Live's config.toml had
    // already lost its `model_catalog_json` projection (proxy cycle /
    // Codex.app rewrite), so `read_live_settings` reconstructs no catalog.
    // The stored mapping must survive the backfill.
    let mut provider = Provider::with_id(
        "deepseek".to_string(),
        "DeepSeek".to_string(),
        json!({
            "auth": { "OPENAI_API_KEY": "sk-deepseek" },
            "config": "model_provider = \"custom\"\nmodel = \"deepseek-v4-pro\"\n",
            "modelCatalog": {
                "models": [
                    { "model": "deepseek-v4-pro", "contextWindow": 1_000_000 }
                ]
            }
        }),
        None,
    );
    provider.category = Some("cn_official".to_string());

    // Live snapshot as captured during switch: no `modelCatalog` field.
    let live_settings = json!({
        "auth": { "OPENAI_API_KEY": "sk-deepseek" },
        "config": "model_provider = \"custom\"\nmodel = \"deepseek-v4-pro\"\n"
    });

    let result =
        restore_live_settings_for_provider_backfill(&AppType::Codex, &provider, live_settings);

    assert_eq!(
        result.get("modelCatalog"),
        provider.settings_config.get("modelCatalog"),
        "switch-away backfill must keep the DB-stored modelCatalog when Live has none"
    );
}

#[test]
fn codex_switch_backfill_keeps_live_catalog_when_db_has_none() {
    // When the DB provider has no stored catalog, a catalog reconstructed
    // from Live (if any) should be left intact — the DB-preference overlay
    // must not wipe it.
    let mut provider = Provider::with_id(
        "deepseek".to_string(),
        "DeepSeek".to_string(),
        json!({
            "auth": { "OPENAI_API_KEY": "sk-deepseek" },
            "config": "model_provider = \"custom\"\nmodel = \"deepseek-v4-pro\"\n"
        }),
        None,
    );
    provider.category = Some("cn_official".to_string());

    let live_settings = json!({
        "auth": { "OPENAI_API_KEY": "sk-deepseek" },
        "config": "model_provider = \"custom\"\nmodel = \"deepseek-v4-pro\"\n",
        "modelCatalog": { "models": [ { "model": "deepseek-v4-pro" } ] }
    });

    let result = restore_live_settings_for_provider_backfill(
        &AppType::Codex,
        &provider,
        live_settings.clone(),
    );

    assert_eq!(
        result.get("modelCatalog"),
        live_settings.get("modelCatalog"),
        "backfill must keep the Live-reconstructed catalog when the DB has none"
    );
}

#[test]
fn codex_switch_backfill_keeps_stored_auth_when_live_has_no_credential() {
    // Repro of #7433: the provider table declares its own Authorization
    // header, so the switch injects no bearer token into config.toml, and
    // default mode deletes the shared auth.json. Live is `{ auth: {}, … }`
    // while the stored key is the only remaining copy — the switch-away
    // backfill must keep it, while still capturing the Live config.toml.
    let mut provider = Provider::with_id(
        "header-auth".to_string(),
        "Header Auth".to_string(),
        json!({
            "auth": { "OPENAI_API_KEY": "sk-db-only" },
            "config": "model_provider = \"custom\"\nmodel = \"old-model\"\n"
        }),
        None,
    );
    provider.category = Some("custom".to_string());

    let live_settings = json!({
        "auth": {},
        "config": "model_provider = \"custom\"\nmodel = \"live-model\"\n"
    });

    let result =
        restore_live_settings_for_provider_backfill(&AppType::Codex, &provider, live_settings);

    assert_eq!(
        result.get("auth"),
        Some(&json!({ "OPENAI_API_KEY": "sk-db-only" })),
        "a credential-less Live auth.json must not erase the stored provider key"
    );
    assert_eq!(
        result.get("config"),
        Some(&json!(
            "model_provider = \"custom\"\nmodel = \"live-model\"\n"
        )),
        "Live still owns the config.toml snapshot"
    );
}

#[test]
fn codex_switch_backfill_keeps_live_auth_when_it_carries_material() {
    // Positive control: a Live auth.json that does carry material stays
    // authoritative (the manual `~/.codex/auth.json` edit path).
    let mut provider = Provider::with_id(
        "custom".to_string(),
        "Custom".to_string(),
        json!({
            "auth": { "OPENAI_API_KEY": "sk-db-stale" },
            "config": "model_provider = \"custom\"\n"
        }),
        None,
    );
    provider.category = Some("custom".to_string());

    let live_settings = json!({
        "auth": { "OPENAI_API_KEY": "sk-live" },
        "config": "model_provider = \"custom\"\n"
    });

    let result =
        restore_live_settings_for_provider_backfill(&AppType::Codex, &provider, live_settings);

    assert_eq!(
        result.get("auth"),
        Some(&json!({ "OPENAI_API_KEY": "sk-live" }))
    );
}

#[test]
fn codex_switch_backfill_strips_synced_mcp_servers() {
    // Live 里的 [mcp_servers] 是 MCP 同步的投影（SSOT 在 DB 表），
    // 回填进供应商存储配置会让已删除的服务器随快照复活。
    let provider = Provider::with_id(
        "prov".to_string(),
        "Prov".to_string(),
        json!({
            "auth": { "OPENAI_API_KEY": "sk-test" },
            "config": "model = \"gpt-5.5\"\n"
        }),
        None,
    );

    let live_settings = json!({
        "auth": { "OPENAI_API_KEY": "sk-test" },
        "config": "model = \"gpt-5.5\"\n\n[mcp_servers.echo]\ntype = \"stdio\"\ncommand = \"echo\"\n"
    });

    let result =
        restore_live_settings_for_provider_backfill(&AppType::Codex, &provider, live_settings);

    let config_text = result
        .get("config")
        .and_then(|v| v.as_str())
        .expect("config text");
    assert!(
            !config_text.contains("mcp_servers"),
            "backfill must strip synced [mcp_servers] from the stored provider config, got: {config_text}"
        );
    assert!(
        config_text.contains("model = \"gpt-5.5\""),
        "non-MCP content must survive the strip"
    );
}

#[test]
fn grok_switch_backfill_strips_synced_mcp_servers() {
    let provider = Provider::with_id(
        "grok".to_string(),
        "Grok".to_string(),
        json!({
            "config": "[models]\ndefault = \"grok-4.5\"\n\n[model.\"grok-4.5\"]\nmodel = \"grok-4.5\"\nbase_url = \"https://example.com/v1\"\nname = \"Example\"\napi_key = \"secret\"\napi_backend = \"responses\"\ncontext_window = 500000\n"
        }),
        None,
    );
    let live_settings = json!({
        "config": "[models]\ndefault = \"grok-4.5\"\n\n[model.\"grok-4.5\"]\nmodel = \"grok-4.5\"\nbase_url = \"https://example.com/v1\"\nname = \"Example\"\napi_key = \"secret\"\napi_backend = \"responses\"\ncontext_window = 500000\n\n[mcp_servers.echo]\ncommand = \"echo\"\n"
    });

    let result =
        restore_live_settings_for_provider_backfill(&AppType::GrokBuild, &provider, live_settings);
    let config_text = result
        .get("config")
        .and_then(Value::as_str)
        .expect("config text");

    assert!(!config_text.contains("mcp_servers"));
    assert!(config_text.contains("model = \"grok-4.5\""));
}

#[test]
fn claude_common_config_remove_strips_what_old_versions_merged() {
    let settings = json!({
        "env": {
            "ANTHROPIC_API_KEY": "sk-test"
        }
    });
    let snippet = r#"{
  "includeCoAuthoredBy": false,
  "env": {
    "CLAUDE_CODE_USE_BEDROCK": "1"
  }
}"#;

    // 旧版切换时把片段深合并进行里的样子。
    let applied = json!({
        "env": {
            "ANTHROPIC_API_KEY": "sk-test",
            "CLAUDE_CODE_USE_BEDROCK": "1"
        },
        "includeCoAuthoredBy": false
    });

    let stripped = remove_common_config_from_settings(&AppType::Claude, &applied, snippet).unwrap();
    assert_eq!(stripped, settings);
}

#[test]
fn codex_common_config_remove_strips_what_old_versions_merged() {
    let settings = json!({
        "auth": {
            "OPENAI_API_KEY": "sk-test"
        },
        "config": "model_provider = \"openai\"\n[general]\nmodel = \"gpt-5\"\n"
    });
    let snippet = "[shared]\nreasoning = \"medium\"\n";

    // 旧版切换时把片段合并进行里的样子。
    let applied = json!({
        "auth": {
            "OPENAI_API_KEY": "sk-test"
        },
        "config": "model_provider = \"openai\"\n[general]\nmodel = \"gpt-5\"\n\n[shared]\nreasoning = \"medium\"\n"
    });

    let stripped = remove_common_config_from_settings(&AppType::Codex, &applied, snippet).unwrap();
    assert_eq!(stripped, settings);
}
