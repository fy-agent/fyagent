#![cfg(test)]
use super::*;

#[test]
fn proxy_gateway_base_url_rejects_unresolved_ephemeral_port() {
    let db = test_db();
    set_proxy_port(&db, 0);

    let err = proxy_gateway_base_url_from_db(&db)
        .expect_err("unresolved ephemeral port should not produce a :0 URL");
    assert!(
        err.to_string().contains("真实监听端口"),
        "unexpected error: {err}"
    );
}

#[test]
fn claude_desktop_apply_writes_3p_profile_and_meta() {
    let temp = TempDir::new().expect("tempdir");
    let paths = test_paths(temp.path());
    let provider = direct_provider("direct");
    let db = test_db();

    apply_provider_to_paths(&db, &provider, &paths).expect("apply provider");

    let normal: Value = read_json_file(&paths.normal_config_path).expect("read normal config");
    let threep: Value = read_json_file(&paths.threep_config_path).expect("read 3p config");
    let profile: Value = read_json_file(&paths.profile_path).expect("read profile");
    let meta: Value = read_json_file(&paths.meta_path).expect("read meta");

    assert_eq!(normal["deploymentMode"], json!("3p"));
    assert_eq!(threep["deploymentMode"], json!("3p"));
    assert_eq!(profile["inferenceProvider"], json!("gateway"));
    assert_eq!(
        profile["inferenceGatewayBaseUrl"],
        json!("https://gateway.example.com")
    );
    assert_eq!(profile["inferenceGatewayApiKey"], json!("test-token"));
    assert_eq!(profile["inferenceGatewayAuthScheme"], json!("bearer"));
    assert_eq!(profile["disableDeploymentModeChooser"], json!(true));
    assert_eq!(profile["coworkEgressAllowedHosts"], json!(["*"]));
    assert!(profile.get("inferenceModels").is_none());
    assert_eq!(meta["appliedId"], json!(PROFILE_ID));
    assert!(meta["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .any(|entry| entry["id"] == json!(PROFILE_ID) && entry["name"] == json!(PROFILE_NAME)));
}

#[test]
fn claude_desktop_direct_can_write_optional_safe_model_ids() {
    let temp = TempDir::new().expect("tempdir");
    let paths = test_paths(temp.path());
    let provider = direct_provider_with_models("direct-models");
    let db = test_db();

    apply_provider_to_paths(&db, &provider, &paths).expect("apply provider");

    let profile: Value = read_json_file(&paths.profile_path).expect("read profile");
    assert_eq!(
        profile["inferenceGatewayBaseUrl"],
        json!("https://gateway.example.com")
    );
    assert_eq!(
        profile["inferenceModels"],
        json!([{ "name": "claude-sonnet-4-6", "supports1m": true }])
    );
}

#[test]
fn claude_desktop_direct_rejects_model_mapping_to_non_claude_upstream() {
    let mut provider = direct_provider_with_models("direct-non-claude");
    provider
        .meta
        .as_mut()
        .expect("meta")
        .claude_desktop_model_routes
        .get_mut("claude-sonnet-4-6")
        .expect("route")
        .model = "mimo-v2.5-pro".to_string();

    let err = validate_provider(&provider).expect_err("direct mapping should fail");
    assert!(err.to_string().contains("本地路由模式"));
}

#[test]
fn claude_desktop_proxy_apply_writes_local_gateway_profile_with_safe_models() {
    let temp = TempDir::new().expect("tempdir");
    let paths = test_paths(temp.path());
    let provider = proxy_provider("proxy");
    let db = test_db();

    apply_provider_to_paths(&db, &provider, &paths).expect("apply proxy provider");

    let profile: Value = read_json_file(&paths.profile_path).expect("read profile");
    assert_eq!(
        profile["inferenceGatewayBaseUrl"],
        json!("http://127.0.0.1:15721/claude-desktop")
    );
    assert_eq!(profile["inferenceGatewayAuthScheme"], json!("bearer"));
    assert_eq!(profile["coworkEgressAllowedHosts"], json!(["*"]));
    assert_ne!(profile["inferenceGatewayApiKey"], json!("test-token"));
    assert!(profile["inferenceGatewayApiKey"]
        .as_str()
        .expect("gateway token")
        .starts_with("ccs-"));
    assert_eq!(
        profile["inferenceModels"],
        json!([{ "name": "claude-sonnet-4-6", "labelOverride": "Kimi K2", "supports1m": true }])
    );
    assert!(!profile.to_string().contains("kimi-k2"));
}

#[test]
fn claude_desktop_proxy_accepts_managed_oauth_providers_without_static_key() {
    for (provider_type, api_format) in [
        ("github_copilot", "openai_chat"),
        ("codex_oauth", "openai_responses"),
        ("xai_oauth", "openai_responses"),
    ] {
        let provider = oauth_proxy_provider(provider_type, provider_type, api_format);
        validate_proxy_provider(&provider).expect("oauth proxy provider should validate");

        let temp = TempDir::new().expect("tempdir");
        let paths = test_paths(temp.path());
        let db = test_db();
        apply_provider_to_paths(&db, &provider, &paths).expect("apply oauth proxy provider");

        let profile: Value = read_json_file(&paths.profile_path).expect("read profile");
        assert_eq!(
            profile["inferenceGatewayBaseUrl"],
            json!("http://127.0.0.1:15721/claude-desktop")
        );
        assert_eq!(
            profile["inferenceModels"],
            json!([{ "name": "claude-sonnet-4-6", "labelOverride": "GPT-5.4" }])
        );
    }
}

#[test]
fn claude_desktop_proxy_maps_known_route_and_rejects_unknown_route() {
    let provider = proxy_provider("proxy");

    let mapped = map_proxy_request_model(
        json!({"model": "claude-sonnet-4-6", "messages": []}),
        &provider,
    )
    .expect("map route");
    assert_eq!(mapped["model"], json!("kimi-k2"));

    let models = model_list_response(&provider).expect("model list");
    assert_eq!(models["data"][0]["id"], json!("claude-sonnet-4-6"));
    assert_eq!(models["data"][0]["supports1m"], json!(true));

    let err = map_proxy_request_model(json!({"model": "claude-opus-4-8"}), &provider)
        .expect_err("unknown route should fail");
    assert!(err.to_string().contains("claude-opus-4-8"));
}

#[test]
fn claude_desktop_proxy_maps_dated_role_alias_via_keyword() {
    // 复现反馈：Claude Desktop 子 agent 请求带发布日期后缀的完整官方名
    // （claude-haiku-4-5-20251001），与 manifest 的简短 route_id（claude-haiku-4-5）
    // 不精确相等，旧逻辑会报 route_unknown。角色关键词回落应将其映射到 Haiku 档。
    let mut provider = proxy_provider("proxy");
    provider
        .meta
        .as_mut()
        .expect("meta")
        .claude_desktop_model_routes = std::collections::HashMap::from([
        (
            "claude-sonnet-4-6".to_string(),
            ClaudeDesktopModelRoute {
                model: "deepseek-v4-pro".to_string(),
                label_override: None,
                supports_1m: Some(true),
            },
        ),
        (
            "claude-opus-4-8".to_string(),
            ClaudeDesktopModelRoute {
                model: "deepseek-v4-pro".to_string(),
                label_override: None,
                supports_1m: Some(true),
            },
        ),
        (
            "claude-haiku-4-5".to_string(),
            ClaudeDesktopModelRoute {
                model: "deepseek-v4-flash".to_string(),
                label_override: None,
                supports_1m: Some(true),
            },
        ),
    ]);

    let mapped = map_proxy_request_model(
        json!({"model": "claude-haiku-4-5-20251001", "messages": []}),
        &provider,
    )
    .expect("dated Haiku alias should map via role keyword");
    assert_eq!(mapped["model"], json!("deepseek-v4-flash"));

    let mapped_sonnet = map_proxy_request_model(
        json!({"model": "claude-sonnet-4-5-20250101", "messages": []}),
        &provider,
    )
    .expect("dated Sonnet alias should map via role keyword");
    assert_eq!(mapped_sonnet["model"], json!("deepseek-v4-pro"));

    // 不含任何角色关键词的模型仍然报错，避免被误映射。
    let err = map_proxy_request_model(json!({"model": "gpt-5"}), &provider)
        .expect_err("model without a role keyword should still fail");
    assert!(err.to_string().contains("gpt-5"));
}

#[test]
fn claude_desktop_proxy_maps_fable_to_opus_tier() {
    // issue #4026/#4049：老用户只配 Sonnet/Opus/Haiku 三档、未显式配置
    // fable 档时，fable 请求按官方分类器降级方向回落到 opus 档兜底。
    let mut provider = proxy_provider("proxy");
    provider
        .meta
        .as_mut()
        .expect("meta")
        .claude_desktop_model_routes = std::collections::HashMap::from([
        (
            "claude-opus-4-8".to_string(),
            ClaudeDesktopModelRoute {
                model: "upstream-opus".to_string(),
                label_override: None,
                supports_1m: Some(true),
            },
        ),
        (
            "claude-sonnet-4-6".to_string(),
            ClaudeDesktopModelRoute {
                model: "upstream-sonnet".to_string(),
                label_override: None,
                supports_1m: Some(true),
            },
        ),
    ]);

    let mapped = map_proxy_request_model(
        json!({"model": "claude-fable-5", "messages": []}),
        &provider,
    )
    .expect("fable should fall back to the opus tier");
    assert_eq!(mapped["model"], json!("upstream-opus"));

    // 带 [1m] 标记与日期后缀的形态也应命中同一回落。
    let mapped_one_m = map_proxy_request_model(
        json!({"model": "claude-fable-5[1m]", "messages": []}),
        &provider,
    )
    .expect("fable with [1m] marker should fall back to the opus tier");
    assert_eq!(mapped_one_m["model"], json!("upstream-opus"));

    let mapped_dated = map_proxy_request_model(
        json!({"model": "claude-fable-5-20260609", "messages": []}),
        &provider,
    )
    .expect("dated fable alias should fall back to the opus tier");
    assert_eq!(mapped_dated["model"], json!("upstream-opus"));
}

#[test]
fn claude_desktop_proxy_fable_without_opus_route_still_errors() {
    // 没有 opus 档可回落时保持精确报错语义，不静默落到其他档。
    let mut provider = proxy_provider("proxy");
    provider
        .meta
        .as_mut()
        .expect("meta")
        .claude_desktop_model_routes = std::collections::HashMap::from([(
        "claude-sonnet-4-6".to_string(),
        ClaudeDesktopModelRoute {
            model: "upstream-sonnet".to_string(),
            label_override: None,
            supports_1m: Some(true),
        },
    )]);

    let err = map_proxy_request_model(
        json!({"model": "claude-fable-5", "messages": []}),
        &provider,
    )
    .expect_err("fable without an opus route should fail");
    assert!(err.to_string().contains("claude-fable-5"));
}

#[test]
fn claude_desktop_proxy_maps_fable_to_dedicated_route() {
    // Desktop 1.12603.1+ fail-all 校验已放行 claude-fable-5，用户可显式配置
    // 独立 fable 档；此时 fable 请求精确命中 fable 档，不再降级到 opus。
    let mut provider = proxy_provider("proxy");
    provider
        .meta
        .as_mut()
        .expect("meta")
        .claude_desktop_model_routes = std::collections::HashMap::from([
        (
            "claude-opus-4-8".to_string(),
            ClaudeDesktopModelRoute {
                model: "upstream-opus".to_string(),
                label_override: None,
                supports_1m: Some(true),
            },
        ),
        (
            "claude-fable-5".to_string(),
            ClaudeDesktopModelRoute {
                model: "upstream-fable".to_string(),
                label_override: None,
                supports_1m: Some(true),
            },
        ),
    ]);

    // 精确匹配优先命中 fable 档
    let mapped = map_proxy_request_model(
        json!({"model": "claude-fable-5", "messages": []}),
        &provider,
    )
    .expect("explicit fable route should match");
    assert_eq!(mapped["model"], json!("upstream-fable"));

    // 带日期后缀经角色关键词回落仍归 fable 档，而非降级 opus
    let mapped_dated = map_proxy_request_model(
        json!({"model": "claude-fable-5-20260609", "messages": []}),
        &provider,
    )
    .expect("dated fable alias should map via fable role keyword");
    assert_eq!(mapped_dated["model"], json!("upstream-fable"));
}

#[test]
fn claude_desktop_proxy_accepts_opus_4_7_4_8_alias_during_rollout() {
    let mut provider = proxy_provider("proxy");
    let current_routes = std::collections::HashMap::from([(
        "claude-opus-4-8".to_string(),
        ClaudeDesktopModelRoute {
            model: "upstream-opus-new".to_string(),
            label_override: None,
            supports_1m: Some(true),
        },
    )]);
    provider
        .meta
        .as_mut()
        .expect("meta")
        .claude_desktop_model_routes = current_routes;

    let mapped = map_proxy_request_model(
        json!({"model": "claude-opus-4-7", "messages": []}),
        &provider,
    )
    .expect("legacy Opus route should map to current route");
    assert_eq!(mapped["model"], json!("upstream-opus-new"));

    let legacy_routes = std::collections::HashMap::from([(
        "claude-opus-4-7".to_string(),
        ClaudeDesktopModelRoute {
            model: "upstream-opus-legacy".to_string(),
            label_override: None,
            supports_1m: Some(true),
        },
    )]);
    provider
        .meta
        .as_mut()
        .expect("meta")
        .claude_desktop_model_routes = legacy_routes;

    let mapped = map_proxy_request_model(
        json!({"model": "claude-opus-4-8", "messages": []}),
        &provider,
    )
    .expect("current Opus route should map to legacy saved route");
    assert_eq!(mapped["model"], json!("upstream-opus-legacy"));
}

#[test]
fn claude_desktop_mimo_anthropic_rewrites_redacted_thinking_for_tool_history() {
    let provider = mimo_anthropic_proxy_provider("mimo");

    let mapped = map_proxy_request_model(
            json!({
                "model": "claude-sonnet-4-6",
                "messages": [{
                    "role": "assistant",
                    "content": [
                        {"type": "redacted_thinking", "data": "opaque"},
                        {"type": "tool_use", "id": "call_1", "name": "read_file", "input": {"path": "README.md"}}
                    ]
                }]
            }),
            &provider,
        )
        .expect("map MiMo route");

    assert_eq!(mapped["model"], json!("mimo-v2.5-pro"));
    assert_eq!(
        mapped["messages"][0]["content"][0]["type"],
        json!("thinking")
    );
    assert_eq!(
        mapped["messages"][0]["content"][0]["thinking"],
        json!("[redacted thinking]")
    );
    assert_eq!(
        mapped["messages"][0]["content"][1]["type"],
        json!("tool_use")
    );
}

#[test]
fn claude_desktop_mimo_anthropic_injects_thinking_for_tool_history_without_one() {
    let provider = mimo_anthropic_proxy_provider("mimo");

    let mapped = map_proxy_request_model(
            json!({
                "model": "claude-sonnet-4-6",
                "messages": [{
                    "role": "assistant",
                    "content": [
                        {"type": "tool_use", "id": "call_1", "name": "read_file", "input": {"path": "README.md"}}
                    ]
                }]
            }),
            &provider,
        )
        .expect("map MiMo route");

    assert_eq!(
        mapped["messages"][0]["content"][0]["type"],
        json!("thinking")
    );
    assert_eq!(
        mapped["messages"][0]["content"][0]["thinking"],
        json!("tool call")
    );
    assert_eq!(
        mapped["messages"][0]["content"][1]["type"],
        json!("tool_use")
    );
}

#[test]
fn claude_desktop_mimo_anthropic_keeps_thinking_text_but_drops_signature() {
    let provider = mimo_anthropic_proxy_provider("mimo");

    let mapped = map_proxy_request_model(
            json!({
                "model": "claude-sonnet-4-6",
                "messages": [{
                    "role": "assistant",
                    "content": [
                        {"type": "thinking", "thinking": "Need to inspect the file.", "signature": "anthropic-signature"},
                        {"type": "tool_use", "id": "call_1", "name": "read_file", "input": {"path": "README.md"}}
                    ]
                }]
            }),
            &provider,
        )
        .expect("map MiMo route");

    assert_eq!(
        mapped["messages"][0]["content"][0]["thinking"],
        json!("Need to inspect the file.")
    );
    assert!(mapped["messages"][0]["content"][0]
        .get("signature")
        .is_none());
}

#[test]
fn claude_desktop_proxy_repairs_legacy_unsafe_route_without_colliding() {
    let mut provider = proxy_provider("proxy");
    provider.meta = Some(ProviderMeta {
        claude_desktop_mode: Some(ClaudeDesktopMode::Proxy),
        api_format: Some("openai_chat".to_string()),
        claude_desktop_model_routes: std::collections::HashMap::from([
            (
                "claude-deepseek-v4-pro".to_string(),
                ClaudeDesktopModelRoute {
                    model: "deepseek-v4-pro".to_string(),
                    label_override: None,
                    supports_1m: Some(true),
                },
            ),
            (
                "claude-old".to_string(),
                ClaudeDesktopModelRoute {
                    model: "legacy-upstream".to_string(),
                    label_override: None,
                    supports_1m: Some(false),
                },
            ),
            (
                "claude-sonnet-5".to_string(),
                ClaudeDesktopModelRoute {
                    model: "claude-sonnet-5".to_string(),
                    label_override: None,
                    supports_1m: Some(false),
                },
            ),
        ]),
        ..Default::default()
    });

    let routes = proxy_model_routes(&provider).expect("routes");
    assert_eq!(routes.len(), 3);
    let repaired = routes
        .iter()
        .find(|route| route.upstream_model == "deepseek-v4-pro")
        .expect("repaired route");
    assert_eq!(repaired.route_id, "claude-opus-5");
    assert_eq!(repaired.label_override.as_deref(), Some("deepseek-v4-pro"));
    assert!(repaired.supports_1m);
    let repaired_old = routes
        .iter()
        .find(|route| route.upstream_model == "legacy-upstream")
        .expect("legacy route should be repaired");
    assert_eq!(repaired_old.route_id, "claude-haiku-4-5");
    assert_eq!(
        repaired_old.label_override.as_deref(),
        Some("legacy-upstream")
    );

    let mapped = map_proxy_request_model(
        json!({"model": "claude-opus-4-8", "messages": []}),
        &provider,
    )
    .expect("map repaired route");
    assert_eq!(mapped["model"], json!("deepseek-v4-pro"));

    let legacy_mapped =
        map_proxy_request_model(json!({"model": "claude-old", "messages": []}), &provider)
            .expect("map stale profile route");
    assert_eq!(legacy_mapped["model"], json!("legacy-upstream"));
}

#[test]
fn claude_desktop_proxy_strips_1m_suffix_before_route_lookup() {
    let mut provider = proxy_provider("proxy");
    provider
        .meta
        .as_mut()
        .expect("meta")
        .claude_desktop_model_routes = std::collections::HashMap::from([
        (
            "claude-sonnet-4-6".to_string(),
            ClaudeDesktopModelRoute {
                model: "upstream-sonnet".to_string(),
                label_override: None,
                supports_1m: Some(true),
            },
        ),
        (
            "claude-opus-4-8".to_string(),
            ClaudeDesktopModelRoute {
                model: "upstream-opus".to_string(),
                label_override: None,
                supports_1m: Some(true),
            },
        ),
    ]);

    let mapped = map_proxy_request_model(
        json!({"model": "claude-opus-4-8[1m]", "messages": []}),
        &provider,
    )
    .expect("compact 1M suffix should map to Opus route");
    assert_eq!(mapped["model"], json!("upstream-opus"));

    let mapped = map_proxy_request_model(
        json!({"model": "claude-sonnet-4-6 [1M]", "messages": []}),
        &provider,
    )
    .expect("spaced uppercase 1M suffix should map to Sonnet route");
    assert_eq!(mapped["model"], json!("upstream-sonnet"));

    let err = map_proxy_request_model(json!({"model": "gpt-5[1m]", "messages": []}), &provider)
        .expect_err("non-Claude route should still fail after stripping 1M suffix");
    assert!(err.to_string().contains("gpt-5[1m]"));
}

#[test]
fn claude_desktop_rejects_1m_suffix_as_model_id() {
    assert!(!is_claude_safe_model_id("claude-sonnet-4-6 [1m]"));
    assert!(!is_claude_safe_model_id("  claude-sonnet-4-6  [1M]  "));
    assert!(!is_claude_safe_model_id("claude-old"));
    assert!(!is_claude_safe_model_id("claude-3-5-sonnet-20241022"));
    assert!(!is_claude_safe_model_id("claude-deepseek-v4-pro"));
    assert!(!is_claude_safe_model_id("claude-gpt-5-4"));
    assert!(!is_claude_safe_model_id("claude-"));
    assert!(!is_claude_safe_model_id("anthropic/claude-"));
    assert!(!is_claude_safe_model_id("sonnet"));
    assert!(!is_claude_safe_model_id("sonnet-"));
    // 角色前缀后无实际标识的退化值必须拒绝
    assert!(!is_claude_safe_model_id("claude-sonnet-"));
    assert!(!is_claude_safe_model_id("claude-opus-"));
    assert!(!is_claude_safe_model_id("anthropic/claude-haiku-"));
    assert!(is_claude_safe_model_id("  claude-sonnet-4-6  "));
    assert!(is_claude_safe_model_id("anthropic/claude-opus-4-8"));
}

#[test]
fn claude_desktop_apply_rolls_back_when_profile_write_fails() {
    let temp = TempDir::new().expect("tempdir");
    let paths = test_paths(temp.path());
    let provider = direct_provider("direct");
    let db = test_db();

    write_json_file(
        &paths.normal_config_path,
        &json!({"deploymentMode": "1p", "normal": true}),
    )
    .expect("write normal");
    write_json_file(
        &paths.threep_config_path,
        &json!({"deploymentMode": "1p", "threep": true}),
    )
    .expect("write 3p");
    fs::write(&paths.config_library_path, "not a directory").expect("block profile parent");

    apply_provider_to_paths(&db, &provider, &paths).expect_err("apply should fail");

    let normal: Value = read_json_file(&paths.normal_config_path).expect("read normal config");
    let threep: Value = read_json_file(&paths.threep_config_path).expect("read 3p config");

    assert_eq!(normal, json!({"deploymentMode": "1p", "normal": true}));
    assert_eq!(threep, json!({"deploymentMode": "1p", "threep": true}));
    assert!(!paths.profile_path.exists());
}

#[test]
fn claude_desktop_refuses_a_meta_file_it_cannot_understand() {
    let temp = TempDir::new().expect("tempdir");
    let paths = test_paths(temp.path());
    let db = test_db();
    if let Some(parent) = paths.meta_path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(&paths.meta_path, "[]").expect("write invalid meta shape");

    apply_provider_to_paths(&db, &direct_provider("direct"), &paths)
        .expect_err("a meta file that is not an object must not be overwritten");

    assert_eq!(fs::read_to_string(&paths.meta_path).unwrap(), "[]");
    assert!(!paths.profile_path.exists());
    assert!(!paths.normal_config_path.exists());
}

#[test]
fn claude_desktop_restore_switches_to_1p_and_removes_fyagent_profile() {
    let temp = TempDir::new().expect("tempdir");
    let paths = test_paths(temp.path());
    let provider = direct_provider("direct");
    let db = test_db();

    apply_provider_to_paths(&db, &provider, &paths).expect("apply provider");
    restore_official_at_paths(&paths).expect("restore official");

    let normal: Value = read_json_file(&paths.normal_config_path).expect("read normal config");
    let threep: Value = read_json_file(&paths.threep_config_path).expect("read 3p config");
    let meta: Value = read_json_file(&paths.meta_path).expect("read meta");
    let profile: Value = read_json_file(&paths.profile_path).expect("profile is kept");

    assert_eq!(normal["deploymentMode"], json!("1p"));
    assert_eq!(threep["deploymentMode"], json!("1p"));
    for key in floor::DESKTOP_PROFILE_FLOOR {
        assert!(profile.get(*key).is_none(), "{key} must be cleared");
    }
    assert!(meta.get("appliedId").is_none());
    assert!(!meta["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .any(|entry| entry["id"] == json!(PROFILE_ID)));
}

/// #4774：用户在 Desktop 里给 FyAgent 的 profile 打开的设置，切换供应商、
/// 切回官方再切回来都不能丢；用户收紧过的出站白名单也不能被改回 `*`。
#[test]
fn claude_desktop_switches_keep_the_users_own_profile_settings() {
    let temp = TempDir::new().expect("tempdir");
    let paths = test_paths(temp.path());
    let db = test_db();

    apply_provider_to_paths(&db, &direct_provider("a"), &paths).expect("apply a");
    let mut profile: Value = read_json_file(&paths.profile_path).expect("read profile");
    profile["userAutoMode"] = json!(true);
    profile["coworkEgressAllowedHosts"] = json!(["corp.example"]);
    fs::write(
        &paths.profile_path,
        serde_json::to_string_pretty(&profile).unwrap(),
    )
    .unwrap();

    apply_provider_to_paths(&db, &direct_provider_with_models("b"), &paths).expect("apply b");
    restore_official_at_paths(&paths).expect("restore official");
    apply_provider_to_paths(&db, &direct_provider("a"), &paths).expect("apply a again");

    let profile: Value = read_json_file(&paths.profile_path).expect("read profile");
    assert_eq!(profile["userAutoMode"], json!(true));
    assert_eq!(profile["coworkEgressAllowedHosts"], json!(["corp.example"]));
    assert_eq!(profile["disableDeploymentModeChooser"], json!(true));
    assert_eq!(profile["inferenceProvider"], json!("gateway"));
    assert!(
        profile.get("inferenceModels").is_none(),
        "the previous provider's models must not linger"
    );
}

#[test]
fn claude_desktop_keeps_other_meta_entries_in_place() {
    let temp = TempDir::new().expect("tempdir");
    let paths = test_paths(temp.path());
    let db = test_db();
    write_json_file(
        &paths.meta_path,
        &json!({
            "entries": [
                {"id": "other-1", "name": "Mine"},
                {"id": PROFILE_ID, "name": "Old name", "note": "kept"},
                {"id": "other-2", "name": "Also mine"}
            ],
            "appliedId": "other-1"
        }),
    )
    .expect("seed meta");

    apply_provider_to_paths(&db, &direct_provider("a"), &paths).expect("apply");
    let meta: Value = read_json_file(&paths.meta_path).expect("read meta");
    assert_eq!(
        meta["entries"],
        json!([
            {"id": "other-1", "name": "Mine"},
            {"id": PROFILE_ID, "name": PROFILE_NAME, "note": "kept"},
            {"id": "other-2", "name": "Also mine"}
        ])
    );
    assert_eq!(meta["appliedId"], json!(PROFILE_ID));

    restore_official_at_paths(&paths).expect("restore");
    let meta: Value = read_json_file(&paths.meta_path).expect("read meta");
    assert_eq!(
        meta["entries"],
        json!([{"id": "other-1", "name": "Mine"}, {"id": "other-2", "name": "Also mine"}])
    );
    assert_eq!(meta["appliedId"], json!("other-1"));
}

#[cfg(target_os = "macos")]
#[test]
fn claude_desktop_profile_with_the_gateway_key_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let temp = TempDir::new().expect("tempdir");
    let paths = test_paths(temp.path());
    apply_provider_to_paths(&test_db(), &direct_provider("a"), &paths).expect("apply");
    let mode = fs::metadata(&paths.profile_path)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
}
