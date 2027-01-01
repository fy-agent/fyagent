#![cfg(test)]
use super::*;

#[tokio::test]
#[serial]
async fn codex_routes_between_official_and_third_party_contracts() {
    let _home = Home::new();
    let native_auth = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": "native-id",
            "access_token": "native-access",
            "refresh_token": "native-refresh",
            "account_id": "acct-native"
        },
        "last_refresh": "2026-01-01T00:00:00Z"
    });
    crate::codex_config::write_codex_live_atomic(&native_auth, Some("model = \"gpt-5.4\"\n"))
        .unwrap();
    let mut official = Provider::with_id(
        crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string(),
        "OpenAI Official".to_string(),
        json!({ "auth": {}, "config": "model = \"gpt-5.4\"\n" }),
        None,
    );
    official.category = Some("official".to_string());
    let relay = Provider::with_id(
        "relay".to_string(),
        "Relay".to_string(),
        json!({
            "auth": { "OPENAI_API_KEY": "sk-relay" },
            "config": "model_provider = \"custom\"\nmodel = \"gpt-5.4\"\n\n[model_providers.custom]\nname = \"custom\"\nbase_url = \"https://relay.example/v1\"\nwire_api = \"responses\"\n"
        }),
        None,
    );
    crate::settings::update_settings(crate::settings::AppSettings {
        preserve_codex_official_auth_on_switch: true,
        ..Default::default()
    })
    .unwrap();
    let state = state_with(AppType::Codex, &[official.clone(), relay], "relay").await;
    // 直连在 relay 上：config.toml 是 relay 的，auth.json 保留原生登录。
    ProviderService::switch(&state, AppType::Codex, "relay").expect("direct relay");
    let config_path = crate::codex_config::get_codex_config_path();
    let auth_path = crate::codex_config::get_codex_auth_path();
    let auth = || -> Value { crate::config::read_json_file(&auth_path).unwrap() };

    enter(&state, &AppType::Codex, false).await.expect("enter");
    let third_party = fs::read_to_string(&config_path).unwrap();
    assert!(
        third_party.contains(PROXY_TOKEN_PLACEHOLDER),
        "{third_party}"
    );
    assert_eq!(
        auth(),
        native_auth,
        "the third-party contract never writes auth.json"
    );
    let relay_row = state
        .db
        .get_provider_by_id("relay", "codex")
        .unwrap()
        .unwrap();
    assert!(
        !relay_row
            .settings_config
            .to_string()
            .contains("native-access"),
        "backfilling on enter must not copy the ChatGPT login into a third-party row: {}",
        relay_row.settings_config
    );

    ProviderService::switch(&state, AppType::Codex, &official.id).expect("route to official");
    let official_contract = fs::read_to_string(&config_path).unwrap();
    let doc: toml::Table = toml::from_str(&official_contract).unwrap();
    // 和官方直连同一个会话桶（内置 openai）：不写选路，顶层改道到代理，客户端带自己的登录。
    assert!(doc.get("model_provider").is_none(), "{official_contract}");
    let base_url = doc["openai_base_url"].as_str().unwrap();
    assert!(
        base_url.starts_with("http://127.0.0.1:") && base_url.ends_with("/v1"),
        "{official_contract}"
    );
    assert!(
        doc["model_providers"].get("fyagent-official").is_none(),
        "{official_contract}"
    );
    assert!(state
        .proxy_service
        .live_has_proxy_placeholder(&AppType::Codex));
    // 第三方路由留下的 custom 表改成休眠形态：指向本地代理、只有占位 Key。
    let dormant = &doc["model_providers"]["custom"];
    assert_eq!(
        dormant["experimental_bearer_token"].as_str(),
        Some(PROXY_TOKEN_PLACEHOLDER)
    );
    assert!(dormant.get("requires_openai_auth").is_none());
    assert!(!official_contract.contains("sk-relay"));
    assert_eq!(auth(), native_auth);

    ProviderService::switch(&state, AppType::Codex, "relay").expect("route back");
    let third_party = fs::read_to_string(&config_path).unwrap();
    assert!(third_party.contains(PROXY_TOKEN_PLACEHOLDER));
    assert!(!third_party.contains("openai_base_url"), "{third_party}");
    exit(&state, &AppType::Codex).await.expect("exit");
    assert_eq!(auth(), native_auth);
    assert!(!state
        .proxy_service
        .live_has_proxy_placeholder(&AppType::Codex));
}

/// 官方做路由时会话和官方直连落在同一个桶：进出代理不换 Codex 选中的 provider id。
#[tokio::test]
#[serial]
async fn codex_official_route_keeps_the_direct_session_bucket() {
    for unified in [false, true] {
        let _home = Home::new();
        let native_auth = json!({
            "auth_mode": "chatgpt",
            "OPENAI_API_KEY": null,
            "tokens": {
                "id_token": "native-id",
                "access_token": "native-access",
                "refresh_token": "native-refresh",
                "account_id": "acct-native"
            },
            "last_refresh": "2026-01-01T00:00:00Z"
        });
        crate::codex_config::write_codex_live_atomic(&native_auth, Some("model = \"gpt-5.4\"\n"))
            .unwrap();
        let mut official = Provider::with_id(
            crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string(),
            "OpenAI Official".to_string(),
            json!({ "auth": {}, "config": "model = \"gpt-5.4\"\n" }),
            None,
        );
        official.category = Some("official".to_string());
        crate::settings::update_settings(crate::settings::AppSettings {
            preserve_codex_official_auth_on_switch: true,
            unify_codex_session_history: unified,
            ..Default::default()
        })
        .unwrap();
        let state = state_with(AppType::Codex, &[official.clone()], &official.id).await;
        ProviderService::switch(&state, AppType::Codex, &official.id).expect("direct official");
        let config_path = crate::codex_config::get_codex_config_path();
        let selector = || -> Option<String> {
            let text = fs::read_to_string(&config_path).unwrap();
            let doc: toml::Table = toml::from_str(&text).unwrap();
            doc.get("model_provider")
                .and_then(|value| value.as_str())
                .map(str::to_string)
        };
        let bucket = if unified {
            Some("custom".to_string())
        } else {
            None
        };
        assert_eq!(selector(), bucket, "direct, unified={unified}");

        enter(&state, &AppType::Codex, false).await.expect("enter");
        let contract = fs::read_to_string(&config_path).unwrap();
        assert_eq!(selector(), bucket, "proxy, unified={unified}: {contract}");
        let doc: toml::Table = toml::from_str(&contract).unwrap();
        if unified {
            assert!(doc.get("openai_base_url").is_none(), "{contract}");
            let mirror = &doc["model_providers"]["custom"];
            assert_eq!(mirror["name"].as_str(), Some("OpenAI"));
            assert_eq!(mirror["requires_openai_auth"].as_bool(), Some(true));
            assert_eq!(mirror["supports_websockets"].as_bool(), Some(false));
            assert!(mirror.get("experimental_bearer_token").is_none());
            assert!(
                mirror["base_url"].as_str().unwrap().ends_with("/v1"),
                "{contract}"
            );
        } else {
            assert!(doc["openai_base_url"].as_str().is_some(), "{contract}");
            assert!(doc.get("model_providers").is_none(), "{contract}");
        }
        assert!(state
            .proxy_service
            .live_has_proxy_placeholder(&AppType::Codex));
        assert_eq!(
            crate::config::read_json_file::<Value>(&crate::codex_config::get_codex_auth_path())
                .unwrap(),
            native_auth
        );

        exit(&state, &AppType::Codex).await.expect("exit");
        let restored = fs::read_to_string(&config_path).unwrap();
        assert_eq!(selector(), bucket, "exit, unified={unified}: {restored}");
        assert!(!restored.contains("openai_base_url"), "{restored}");
        assert!(!state
            .proxy_service
            .live_has_proxy_placeholder(&AppType::Codex));
    }
}

#[tokio::test]
#[serial]
async fn codex_a_login_refreshed_during_the_switch_is_never_overwritten() {
    let _home = Home::new();
    set_preservation(false);
    seed_codex("", Some(&chatgpt_login("acct")));
    let [a, _] = codex_a_b();
    let official = codex_official();
    let state = state_with(AppType::Codex, &[a, official.clone()], &official.id).await;

    // 发布 config.toml 时 Codex CLI 刷新登录，不应阻断配置切换。
    let mut refreshed = chatgpt_login("acct");
    refreshed["tokens"]["refresh_token"] = json!("refresh-acct-2");
    let fresh = refreshed.to_string();
    failpoint::on_before_publish(Some(Box::new(move |_, path: &std::path::Path| {
        if path == codex_config_path() {
            fs::write(codex_auth_path(), &fresh).unwrap();
        }
    })));
    let result = ProviderService::switch(&state, AppType::Codex, "a");
    failpoint::on_before_publish(None);

    assert!(
        result.is_ok(),
        "a native login refresh does not block a config-only switch"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(codex_auth_path()).unwrap()).unwrap(),
        refreshed
    );
    assert_eq!(codex_doc()["model"].as_str(), Some("gpt-a"));
    assert_eq!(direct(&state, &AppType::Codex).as_deref(), Some("a"));
    assert!(
        state::pending(&DeviceStore::for_device(), "codex")
            .unwrap()
            .is_none(),
        "an operation that never published leaves no pending"
    );
}
