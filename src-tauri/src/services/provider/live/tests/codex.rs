#![cfg(test)]
use super::*;

#[test]
#[serial_test::serial]
fn gemini_live_rejects_unparseable_settings_without_writing_any_files() {
    for existing_env in [false, true] {
        for name in ["Google", "Packycode", "Custom Gemini"] {
            for config in [Some(json!({"theme": "new"})), Some(Value::Null), None] {
                super::super::super::tests::with_test_home(|state, home| {
                    crate::settings::reload_settings().expect("reload settings");
                    let dir = crate::gemini_config::get_gemini_dir();
                    assert_eq!(dir, home.join(".gemini"));
                    fs::create_dir_all(&dir).expect("create Gemini dir");
                    let settings_path = dir.join("settings.json");
                    let env_path = dir.join(".env");
                    let other_paths = [
                        env_path.clone(),
                        crate::config::rolling_backup_path(&settings_path),
                        settings_path.with_file_name("settings.json.fyagent.undo.json"),
                        crate::config::rolling_backup_path(&env_path),
                        env_path.with_file_name(".env.fyagent.undo.json"),
                    ];
                    if existing_env {
                        fs::write(&env_path, "# keep my env\nGEMINI_API_KEY=original\n").unwrap();
                        for path in &other_paths[1..] {
                            fs::write(path, "existing recovery data\n").unwrap();
                        }
                    }
                    let before: Vec<_> =
                        other_paths.iter().map(|path| fs::read(path).ok()).collect();
                    let mut settings = json!({"env": {"GEMINI_API_KEY": "replacement"}});
                    if let Some(config) = &config {
                        settings["config"] = config.clone();
                    }
                    let provider = Provider::with_id(
                        "gemini-test".to_string(),
                        name.to_string(),
                        settings,
                        None,
                    );

                    for original in [
                            "{\n// keep my MCP\n\"mcpServers\": {\"custom\": {\"command\": \"custom-mcp\"}}\n}\n",
                            "{\"mcpServers\":",
                            " \t\r\n",
                            "",
                        ] {
                            fs::write(&settings_path, original).expect("seed invalid settings");
                            let error = super::super::super::gemini_direct::reapply(
                                state.db.as_ref(),
                                &provider,
                            )
                            .expect_err("reject invalid JSON");
                            assert!(
                                matches!(
                                    error,
                                    AppError::Localized {
                                        key: "live.parse_error",
                                        ..
                                    }
                                ),
                                "{error:?}"
                            );
                            assert_eq!(fs::read(&settings_path).unwrap(), original.as_bytes());
                            for (path, original_bytes) in other_paths.iter().zip(&before) {
                                if let Some(bytes) = original_bytes {
                                    assert_eq!(&fs::read(path).unwrap(), bytes, "{}", path.display());
                                } else {
                                    assert!(!path.exists(), "{} must not be created", path.display());
                                }
                            }
                            assert_eq!(fs::read_dir(&dir).unwrap().count(), if existing_env { 6 } else { 1 });
                        }
                });
            }
        }
    }
}

#[test]
#[serial_test::serial]
fn gemini_live_preserves_mcp_and_other_settings() {
    for (name, selected_type) in [
        ("Google", "oauth-personal"),
        ("Packycode", "gemini-api-key"),
        ("Custom Gemini", "gemini-api-key"),
    ] {
        super::super::super::tests::with_test_home(|state, home| {
            crate::settings::reload_settings().expect("reload settings");
            let settings_path = crate::gemini_config::get_gemini_settings_path();
            assert_eq!(settings_path, home.join(".gemini").join("settings.json"));
            fs::create_dir_all(settings_path.parent().unwrap()).expect("create Gemini dir");
            let original = json!({
                "mcpServers": {"custom": {"command": "custom-mcp", "args": ["--keep"]}},
                "otherField": {"keep": true},
                "theme": "old",
                "security": {"auth": {"selectedType": "old", "otherAuth": "preserved"}}
            });
            fs::write(&settings_path, serde_json::to_vec(&original).unwrap()).unwrap();
            let provider = Provider::with_id(
                "gemini-test".to_string(),
                name.to_string(),
                json!({"env": {"GEMINI_API_KEY": "replacement"}, "config": {"theme": "new"}}),
                None,
            );

            super::super::super::gemini_direct::reapply(state.db.as_ref(), &provider)
                .expect("write Gemini live settings");

            let updated: Value = read_json_file(&settings_path).unwrap();
            let mut expected = original;
            expected["security"]["auth"]["selectedType"] = json!(selected_type);
            assert_eq!(updated, expected);
            assert_eq!(
                crate::gemini_config::read_gemini_env()
                    .unwrap()
                    .get("GEMINI_API_KEY")
                    .map(String::as_str),
                Some("replacement")
            );
        });
    }
}

#[test]
#[serial_test::serial]
fn gemini_live_creates_missing_settings() {
    super::super::super::tests::with_test_home(|state, home| {
        crate::settings::reload_settings().expect("reload settings");
        let settings_path = crate::gemini_config::get_gemini_settings_path();
        assert_eq!(settings_path, home.join(".gemini").join("settings.json"));
        assert!(!settings_path.exists());
        let provider = Provider::with_id(
            "gemini-test".to_string(),
            "Custom Gemini".to_string(),
            json!({"env": {"GEMINI_API_KEY": "replacement"}, "config": {"theme": "new"}}),
            None,
        );

        super::super::super::gemini_direct::reapply(state.db.as_ref(), &provider)
            .expect("create Gemini live settings");

        let updated: Value = read_json_file(&settings_path).unwrap();
        assert_eq!(
            updated,
            json!({
                "security": {"auth": {"selectedType": "gemini-api-key"}}
            })
        );
        assert!(crate::gemini_config::get_gemini_env_path().exists());
    });
}

#[test]
fn kimi_for_coding_effective_settings_backfill_256k_context() {
    let db = Database::memory().expect("create memory db");
    let provider = Provider::with_id(
        "kimi-for-coding".to_string(),
        "Kimi For Coding".to_string(),
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://api.kimi.com/coding/",
                "ANTHROPIC_MODEL": "kimi-for-coding",
                "CLAUDE_CODE_AUTO_COMPACT_WINDOW": "262144"
            }
        }),
        None,
    );

    let effective = build_effective_settings_with_common_config(&db, &AppType::Claude, &provider)
        .expect("build effective settings");
    assert_eq!(
        effective["env"]["CLAUDE_CODE_MAX_CONTEXT_TOKENS"],
        json!("262144")
    );
    assert_eq!(
        effective["env"]["CLAUDE_CODE_AUTO_COMPACT_WINDOW"],
        json!("262144")
    );
}

#[test]
fn kimi_for_coding_context_defaults_preserve_user_overrides() {
    let db = Database::memory().expect("create memory db");
    let provider = Provider::with_id(
        "kimi-for-coding".to_string(),
        "Kimi For Coding".to_string(),
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://api.kimi.com/coding",
                "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "300000",
                "CLAUDE_CODE_AUTO_COMPACT_WINDOW": "250000"
            }
        }),
        None,
    );

    let effective = build_effective_settings_with_common_config(&db, &AppType::Claude, &provider)
        .expect("build effective settings");
    assert_eq!(
        effective["env"]["CLAUDE_CODE_MAX_CONTEXT_TOKENS"],
        json!("300000")
    );
    assert_eq!(
        effective["env"]["CLAUDE_CODE_AUTO_COMPACT_WINDOW"],
        json!("250000")
    );
}

#[test]
fn kimi_for_coding_backfill_strips_only_injected_context_default() {
    let db = Database::memory().expect("create memory db");
    let provider = Provider::with_id(
        "kimi-for-coding".to_string(),
        "Kimi For Coding".to_string(),
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://api.kimi.com/coding/",
                "CLAUDE_CODE_AUTO_COMPACT_WINDOW": "262144"
            }
        }),
        None,
    );

    let live = build_effective_settings_with_common_config(&db, &AppType::Claude, &provider)
        .expect("build effective settings");
    let backfilled = strip_common_config_from_live_settings(&db, &AppType::Claude, &provider, live);
    assert!(backfilled["env"]
        .get("CLAUDE_CODE_MAX_CONTEXT_TOKENS")
        .is_none());
    assert_eq!(
        backfilled["env"]["CLAUDE_CODE_AUTO_COMPACT_WINDOW"],
        json!("262144")
    );
}

#[test]
fn codex_oauth_effective_settings_backfill_gpt_context_defaults() {
    let db = Database::memory().expect("create memory db");
    let mut provider = Provider::with_id(
        "codex-oauth".to_string(),
        "Codex".to_string(),
        json!({
            "env": {
                "ANTHROPIC_MODEL": "gpt-5.6"
            }
        }),
        None,
    );
    provider.meta = Some(crate::provider::ProviderMeta {
        provider_type: Some("codex_oauth".to_string()),
        ..Default::default()
    });

    let effective = build_effective_settings_with_common_config(&db, &AppType::Claude, &provider)
        .expect("build effective settings");
    assert_eq!(
        effective["env"]["CLAUDE_CODE_MAX_CONTEXT_TOKENS"],
        json!("372000")
    );
    assert_eq!(
        effective["env"]["CLAUDE_CODE_AUTO_COMPACT_WINDOW"],
        json!("372000")
    );
}

#[test]
fn codex_oauth_context_defaults_preserve_user_overrides() {
    let db = Database::memory().expect("create memory db");
    let mut provider = Provider::with_id(
        "codex-oauth".to_string(),
        "Codex".to_string(),
        json!({
            "env": {
                "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "500000",
                "CLAUDE_CODE_AUTO_COMPACT_WINDOW": "350000"
            }
        }),
        None,
    );
    provider.meta = Some(crate::provider::ProviderMeta {
        provider_type: Some("codex_oauth".to_string()),
        ..Default::default()
    });

    let effective = build_effective_settings_with_common_config(&db, &AppType::Claude, &provider)
        .expect("build effective settings");
    assert_eq!(
        effective["env"]["CLAUDE_CODE_MAX_CONTEXT_TOKENS"],
        json!("500000")
    );
    assert_eq!(
        effective["env"]["CLAUDE_CODE_AUTO_COMPACT_WINDOW"],
        json!("350000")
    );
}

#[test]
fn codex_oauth_context_defaults_ignore_legacy_common_config_values() {
    let db = Database::memory().expect("create memory db");
    db.set_config_snippet(
        AppType::Claude.as_str(),
        Some(
            json!({
                "env": {
                    "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "262144",
                    "CLAUDE_CODE_AUTO_COMPACT_WINDOW": "262144"
                }
            })
            .to_string(),
        ),
    )
    .expect("save legacy common config");
    let mut provider = Provider::with_id(
        "codex-oauth".to_string(),
        "Codex".to_string(),
        json!({ "env": { "ANTHROPIC_MODEL": "gpt-5.6" } }),
        None,
    );
    provider.meta = Some(crate::provider::ProviderMeta {
        provider_type: Some("codex_oauth".to_string()),
        common_config_enabled: Some(true),
        ..Default::default()
    });

    let effective = build_effective_settings_with_common_config(&db, &AppType::Claude, &provider)
        .expect("build effective settings");
    assert_eq!(
        effective["env"]["CLAUDE_CODE_MAX_CONTEXT_TOKENS"],
        json!("372000")
    );
    assert_eq!(
        effective["env"]["CLAUDE_CODE_AUTO_COMPACT_WINDOW"],
        json!("372000")
    );
}

#[test]
fn codex_oauth_context_defaults_skip_non_gpt56_models() {
    let db = Database::memory().expect("create memory db");
    db.set_config_snippet(
        AppType::Claude.as_str(),
        Some(
            json!({
                "env": {
                    "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "262144",
                    "CLAUDE_CODE_AUTO_COMPACT_WINDOW": "262144"
                }
            })
            .to_string(),
        ),
    )
    .expect("save legacy common config");
    let mut provider = Provider::with_id(
        "codex-oauth".to_string(),
        "Codex".to_string(),
        json!({
            "env": {
                "ANTHROPIC_MODEL": "gpt-5.5",
                "CLAUDE_CODE_AUTO_COMPACT_WINDOW": "300000"
            }
        }),
        None,
    );
    provider.meta = Some(crate::provider::ProviderMeta {
        provider_type: Some("codex_oauth".to_string()),
        common_config_enabled: Some(true),
        ..Default::default()
    });

    let effective = build_effective_settings_with_common_config(&db, &AppType::Claude, &provider)
        .expect("build effective settings");
    // 旧模型不注入 372K 默认值，遗留共享片段带进来的值也要剥掉
    assert!(effective["env"]
        .get("CLAUDE_CODE_MAX_CONTEXT_TOKENS")
        .is_none());
    // 用户显式写在供应商配置里的值仍然生效
    assert_eq!(
        effective["env"]["CLAUDE_CODE_AUTO_COMPACT_WINDOW"],
        json!("300000")
    );
}

/// 往返不动点：注入产物只活在 live，切走回灌后存储配置必须与注入前一致，
/// 否则程序默认值固化成"用户显式值"，之后调默认值永远压不动。
#[test]
fn codex_oauth_backfill_strips_injected_context_defaults() {
    let db = Database::memory().expect("create memory db");
    let mut provider = Provider::with_id(
        "codex-oauth".to_string(),
        "Codex".to_string(),
        json!({ "env": { "ANTHROPIC_MODEL": "gpt-5.6" } }),
        None,
    );
    provider.meta = Some(crate::provider::ProviderMeta {
        provider_type: Some("codex_oauth".to_string()),
        ..Default::default()
    });

    // 模拟写 live：注入了两个上下文默认值
    let live = build_effective_settings_with_common_config(&db, &AppType::Claude, &provider)
        .expect("build effective settings");
    assert_eq!(
        live["env"]["CLAUDE_CODE_MAX_CONTEXT_TOKENS"],
        json!("372000")
    );

    // 模拟切走回灌：注入产物被剥掉，其余字段原样保留
    let backfilled = strip_common_config_from_live_settings(&db, &AppType::Claude, &provider, live);
    assert!(backfilled["env"]
        .get("CLAUDE_CODE_MAX_CONTEXT_TOKENS")
        .is_none());
    assert!(backfilled["env"]
        .get("CLAUDE_CODE_AUTO_COMPACT_WINDOW")
        .is_none());
    assert_eq!(backfilled["env"]["ANTHROPIC_MODEL"], json!("gpt-5.6"));
}

#[test]
fn codex_oauth_backfill_keeps_user_context_values() {
    let db = Database::memory().expect("create memory db");
    let mut provider = Provider::with_id(
        "codex-oauth".to_string(),
        "Codex".to_string(),
        json!({
            "env": {
                "ANTHROPIC_MODEL": "gpt-5.6",
                "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "500000"
            }
        }),
        None,
    );
    provider.meta = Some(crate::provider::ProviderMeta {
        provider_type: Some("codex_oauth".to_string()),
        ..Default::default()
    });

    // live 里：MAX 是用户显式值；ACW 被用户手改成了非默认数字
    let live = json!({
        "env": {
            "ANTHROPIC_MODEL": "gpt-5.6",
            "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "500000",
            "CLAUDE_CODE_AUTO_COMPACT_WINDOW": "300000"
        }
    });
    let backfilled = strip_common_config_from_live_settings(&db, &AppType::Claude, &provider, live);
    assert_eq!(
        backfilled["env"]["CLAUDE_CODE_MAX_CONTEXT_TOKENS"],
        json!("500000")
    );
    assert_eq!(
        backfilled["env"]["CLAUDE_CODE_AUTO_COMPACT_WINDOW"],
        json!("300000")
    );
}

#[test]
fn claude_common_config_apply_and_remove_roundtrip_for_non_overlapping_fields() {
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

    let applied = apply_common_config_to_settings(&AppType::Claude, &settings, snippet).unwrap();
    assert_eq!(applied["includeCoAuthoredBy"], json!(false));
    assert_eq!(applied["env"]["CLAUDE_CODE_USE_BEDROCK"], json!("1"));

    let stripped = remove_common_config_from_settings(&AppType::Claude, &applied, snippet).unwrap();
    assert_eq!(stripped, settings);
}

#[test]
fn codex_common_config_apply_and_remove_roundtrip_for_non_overlapping_fields() {
    let settings = json!({
        "auth": {
            "OPENAI_API_KEY": "sk-test"
        },
        "config": "model_provider = \"openai\"\n[general]\nmodel = \"gpt-5\"\n"
    });
    let snippet = "[shared]\nreasoning = \"medium\"\n";

    let applied = apply_common_config_to_settings(&AppType::Codex, &settings, snippet).unwrap();
    let applied_config = applied["config"].as_str().unwrap_or_default();
    assert!(applied_config.contains("[shared]"));
    assert!(applied_config.contains("reasoning = \"medium\""));

    let stripped = remove_common_config_from_settings(&AppType::Codex, &applied, snippet).unwrap();
    assert_eq!(stripped, settings);
}

#[test]
fn codex_managed_oauth_live_auth_matches_codex_cli_shape() {
    assert_eq!(
            codex_managed_oauth_live_auth(
                "acct-managed",
                "access-token",
                Some("id-token"),
                "refresh-token",
                "2026-01-02T03:04:05.000000000Z",
            ),
            json!({
                "auth_mode": "chatgpt",
                "OPENAI_API_KEY": null,
                "tokens": {
                    "id_token": "id-token",
                    "access_token": "access-token",
                    "refresh_token": "refresh-token",
                    "account_id": "acct-managed"
                },
                "last_refresh": "2026-01-02T03:04:05.000000000Z"
            }),
            "managed live auth must carry refresh_token + last_refresh so the Codex CLI can self-refresh"
        );
}

#[test]
fn codex_managed_oauth_live_auth_without_id_token_omits_it() {
    assert_eq!(
        codex_managed_oauth_live_auth(
            "acct-managed",
            "access-token",
            None,
            "refresh-token",
            "2026-01-02T03:04:05.000000000Z",
        ),
        json!({
            "auth_mode": "chatgpt",
            "OPENAI_API_KEY": null,
            "tokens": {
                "access_token": "access-token",
                "refresh_token": "refresh-token",
                "account_id": "acct-managed"
            },
            "last_refresh": "2026-01-02T03:04:05.000000000Z"
        }),
        "without a stored id_token the field is omitted rather than written as null"
    );
}

#[test]
fn follow_login_backfill_preserves_latest_live_tokens() {
    let mut provider = Provider::with_id(
        "follow-login".to_string(),
        "OpenAI Official".to_string(),
        json!({ "auth": {}, "config": "" }),
        None,
    );
    provider.category = Some("official".to_string());
    let mut live_settings = json!({
        "auth": {
            "auth_mode": "chatgpt",
            "tokens": {
                "access_token": "live-access-secret",
                "refresh_token": "live-refresh-secret"
            }
        },
        "config": ""
    });

    strip_codex_managed_oauth_auth_for_backfill(&provider, &mut live_settings);

    assert_eq!(
        live_settings["auth"]["tokens"]["refresh_token"],
        json!("live-refresh-secret")
    );
}

#[test]
fn category_less_fixed_follow_login_backfill_preserves_auth_and_strips_live_only_config() {
    let provider = Provider::with_id(
        crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string(),
        "OpenAI Official".to_string(),
        json!({ "auth": {}, "config": "" }),
        None,
    );
    let injected_config = crate::codex_config::inject_codex_unified_session_bucket("")
        .expect("inject unified session bucket");
    let live_settings = json!({
        "auth": {
            "auth_mode": "chatgpt",
            "tokens": { "refresh_token": "live-refresh-secret" }
        },
        "config": injected_config
    });

    let backfilled =
        restore_live_settings_for_provider_backfill(&AppType::Codex, &provider, live_settings);

    assert_eq!(
        backfilled["auth"]["tokens"]["refresh_token"],
        json!("live-refresh-secret")
    );
    assert_eq!(backfilled["config"], json!(""));
}

#[test]
fn category_less_fixed_follow_login_backfill_preserves_logout() {
    let provider = Provider::with_id(
        crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string(),
        "OpenAI Official".to_string(),
        json!({
            "auth": {
                "auth_mode": "chatgpt",
                "tokens": { "refresh_token": "old-refresh-token" }
            },
            "config": "model = \"old-model\"\n"
        }),
        None,
    );
    assert!(crate::proxy::providers::is_codex_official_provider(
        &provider
    ));

    for live_auth in [json!({}), json!({ "auth_mode": "chatgpt" })] {
        let live_settings = json!({
            "auth": live_auth,
            "config": "model = \"live-model\"\n"
        });
        let backfilled = restore_live_settings_for_provider_backfill(
            &AppType::Codex,
            &provider,
            live_settings.clone(),
        );

        assert_eq!(
            backfilled, live_settings,
            "a legacy official card must not restore the stored login after logout"
        );
    }
}

#[test]
fn category_less_fixed_third_party_backfill_keeps_stored_api_key() {
    let provider = Provider::with_id(
        crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string(),
        "Custom API".to_string(),
        json!({
            "auth": { "OPENAI_API_KEY": "sk-db-only" },
            "config": "model_provider = \"custom\"\n"
        }),
        None,
    );
    assert!(!crate::proxy::providers::is_codex_official_provider(
        &provider
    ));
    let backfilled = restore_live_settings_for_provider_backfill(
        &AppType::Codex,
        &provider,
        json!({ "auth": {}, "config": "model_provider = \"custom\"\n" }),
    );

    assert_eq!(backfilled, provider.settings_config);
}

#[test]
fn backfill_never_persists_native_tokens_into_managed_provider_config() {
    // 托管 provider 的存储配置以占位 auth 表示；但 live 里此刻是用户自己
    // 浏览器登录的原生 auth（含真实 refresh_token）。backfill 必须把 live
    // auth 换回存储占位，绝不把原生 access/refresh_token 回填进 DB 配置。
    let mut provider = Provider::with_id(
        "openai-official".to_string(),
        "OpenAI Official".to_string(),
        json!({
            "auth": {},
            "config": ""
        }),
        None,
    );
    provider.category = Some("official".to_string());
    provider.meta = Some(ProviderMeta {
        auth_binding: Some(AuthBinding {
            source: AuthBindingSource::ManagedAccount,
            auth_provider: Some("codex_oauth".to_string()),
            account_id: Some("acct-managed".to_string()),
        }),
        ..Default::default()
    });

    let mut live_settings = json!({
        "auth": {
            "OPENAI_API_KEY": null,
            "tokens": {
                "id_token": "native-id",
                "access_token": "native-access-secret",
                "refresh_token": "native-refresh-secret",
                "account_id": "acct-native"
            },
            "last_refresh": "2026-01-01T00:00:00Z"
        },
        "config": ""
    });

    strip_codex_managed_oauth_auth_for_backfill(&provider, &mut live_settings);

    assert_eq!(
        live_settings.get("auth"),
        Some(&json!({})),
        "managed provider backfill must reset live auth to the stored placeholder"
    );
    let serialized = live_settings.to_string();
    assert!(
        !serialized.contains("native-refresh-secret"),
        "native refresh_token must not leak into a managed provider's backfilled config"
    );
    assert!(
        !serialized.contains("native-access-secret"),
        "native access_token must not leak into a managed provider's backfilled config"
    );
}

#[test]
fn backfill_leaves_non_managed_provider_auth_untouched() {
    // 非托管 provider 不受此剥离影响：其 auth 就该原样保留。
    let mut provider = Provider::with_id(
        "custom".to_string(),
        "Custom".to_string(),
        json!({ "auth": { "OPENAI_API_KEY": "user-key" }, "config": "" }),
        None,
    );
    provider.category = Some("custom".to_string());

    let mut live_settings = json!({
        "auth": { "OPENAI_API_KEY": "user-key" },
        "config": ""
    });
    let before = live_settings.clone();
    strip_codex_managed_oauth_auth_for_backfill(&provider, &mut live_settings);
    assert_eq!(
        live_settings, before,
        "non-managed provider auth must be left untouched by managed-oauth backfill stripping"
    );
}
