#![cfg(test)]
use super::*;

#[tokio::test]
#[serial]
async fn codex_direct_switch_replaces_only_key_fields_and_round_trips() {
    let _home = Home::new();
    set_preservation(true);
    seed_codex(CODEX_USER_LIVE, None);
    let state = state_with(AppType::Codex, &codex_a_b(), "a").await;

    ProviderService::switch(&state, AppType::Codex, "b").expect("switch to b");
    let on_b = codex_text();
    let doc = codex_doc();
    assert_eq!(doc["model_provider"].as_str(), Some("custom"));
    assert_eq!(doc["model"].as_str(), Some("gpt-b"));
    let route = &doc["model_providers"]["custom"];
    assert_eq!(route["base_url"].as_str(), Some("https://b.example/v1"));
    assert_eq!(route["experimental_bearer_token"].as_str(), Some("sk-b"));
    assert!(!on_b.contains("sk-a"), "A's key is gone: {on_b}");
    // A 带进来的独有字段（值没被改过）删掉；嵌在 [agents] 里的模型名只删那一个键。
    assert!(doc.get("model_context_window").is_none(), "{on_b}");
    assert!(doc["agents"].get("default_subagent_model").is_none());
    assert_eq!(doc["agents"]["max_threads"].as_integer(), Some(4));
    assert_eq!(codex_user_parts(&on_b).len(), 6, "{on_b}");

    ProviderService::switch(&state, AppType::Codex, "a").expect("back to a");
    let on_a = codex_text();
    let doc = codex_doc();
    assert_eq!(doc["model"].as_str(), Some("gpt-a"));
    assert_eq!(doc["model_context_window"].as_integer(), Some(200000));
    assert_eq!(
        doc["agents"]["default_subagent_model"].as_str(),
        Some("gpt-a-mini")
    );
    assert_eq!(codex_user_parts(&on_a).len(), 6, "{on_a}");

    // 第二轮往返字节稳定。
    ProviderService::switch(&state, AppType::Codex, "b").expect("to b again");
    assert_eq!(codex_text(), on_b);
    ProviderService::switch(&state, AppType::Codex, "a").expect("to a again");
    assert_eq!(codex_text(), on_a);
}

/// 行里自己指定的模型目录指针跟着这一家走：切走时删掉，切到生成了目录的那家就换成
/// CC Switch 自己的指针；代理契约带进来的，退出代理时同样删掉。用户直接写进 live 的
/// 指针一直留着。
#[tokio::test]
#[serial]
async fn codex_a_row_catalog_pointer_leaves_with_its_provider() {
    let _home = Home::new();
    set_preservation(true);
    seed_codex(CODEX_USER_LIVE, None);
    let a = codex_row(
        "a",
        "https://a.example/v1",
        "model_catalog_json = \"/work/a-catalog.json\"",
    );
    let mut b = codex_row("b", "https://b.example/v1", "");
    b.settings_config["modelCatalog"] = json!({ "models": [{ "model": "gpt-b" }] });
    let c = codex_row("c", "https://c.example/v1", "");
    let state = state_with(AppType::Codex, &[a, b, c], "c").await;
    let pointer = || {
        codex_doc()
            .get("model_catalog_json")
            .and_then(|value| value.as_str().map(str::to_string))
    };
    let ours = crate::live::project::codex::CATALOG_FILENAME;

    ProviderService::switch(&state, AppType::Codex, "a").expect("to a");
    assert_eq!(pointer().as_deref(), Some("/work/a-catalog.json"));
    ProviderService::switch(&state, AppType::Codex, "b").expect("to b");
    assert_eq!(pointer().as_deref(), Some(ours), "{}", codex_text());
    ProviderService::switch(&state, AppType::Codex, "a").expect("back to a");
    ProviderService::switch(&state, AppType::Codex, "c").expect("to c");
    assert_eq!(pointer(), None, "{}", codex_text());

    // 代理模式：路由从 c 换到 a，契约带进 a 的指针；退出代理写回直连 c 时删掉。
    enter(&state, &AppType::Codex, false).await.expect("enter");
    ProviderService::switch(&state, AppType::Codex, "a").expect("route to a");
    assert_eq!(pointer().as_deref(), Some("/work/a-catalog.json"));
    exit(&state, &AppType::Codex).await.expect("exit");
    assert_eq!(pointer(), None, "{}", codex_text());

    // 指针是关键字段：手写进 live 的值不保留，有目录时换成 CC Switch 的，没有就删。
    let with_user = format!("model_catalog_json = \"/work/mine.json\"\n{}", codex_text());
    fs::write(codex_config_path(), with_user).unwrap();
    ProviderService::switch(&state, AppType::Codex, "b").expect("to b");
    assert_eq!(pointer().as_deref(), Some(ours), "{}", codex_text());
    let with_user = codex_text().replace(
        &format!("model_catalog_json = \"{ours}\""),
        "model_catalog_json = \"/work/mine.json\"",
    );
    fs::write(codex_config_path(), with_user).unwrap();
    ProviderService::switch(&state, AppType::Codex, "c").expect("to c");
    assert_eq!(pointer(), None, "{}", codex_text());
}

#[tokio::test]
#[serial]
async fn codex_exclusive_fields_the_user_changed_stay() {
    let _home = Home::new();
    set_preservation(true);
    seed_codex(CODEX_USER_LIVE, None);
    let state = state_with(AppType::Codex, &codex_a_b(), "a").await;
    let edited = CODEX_USER_LIVE.replace(
        "model_context_window = 200000",
        "model_context_window = 150000",
    );
    seed_codex(&edited, None);

    ProviderService::switch(&state, AppType::Codex, "b").expect("switch to b");
    assert_eq!(
        codex_doc()["model_context_window"].as_integer(),
        Some(150000),
        "a value the user changed is not A's to remove"
    );
}

#[tokio::test]
#[serial]
async fn codex_official_switch_leaves_a_dormant_route_table() {
    let _home = Home::new();
    set_preservation(true);
    seed_codex(CODEX_USER_LIVE, Some(&chatgpt_login("acct")));
    let [a, b] = codex_a_b();
    let state = state_with(AppType::Codex, &[a, b, codex_official()], "a").await;

    ProviderService::switch(
        &state,
        AppType::Codex,
        crate::database::CODEX_OFFICIAL_PROVIDER_ID,
    )
    .expect("switch to official");
    let text = codex_text();
    let doc = codex_doc();
    assert!(doc.get("model_provider").is_none(), "{text}");
    let dormant = &doc["model_providers"]["custom"];
    assert_eq!(
        dormant["base_url"].as_str(),
        Some("http://127.0.0.1:15721/v1"),
        "the dormant table points at the configured local proxy: {text}"
    );
    assert_eq!(
        dormant["experimental_bearer_token"].as_str(),
        Some(PROXY_TOKEN_PLACEHOLDER)
    );
    assert!(dormant.get("name").is_some(), "Codex loads it: {text}");
    assert!(!text.contains("sk-a"), "no real key stays behind: {text}");
    assert_eq!(codex_user_parts(&text).len(), 6, "{text}");
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(codex_auth_path()).unwrap()).unwrap(),
        chatgpt_login("acct"),
        "the official login is untouched"
    );
}

#[tokio::test]
#[serial]
async fn codex_an_active_profile_overriding_the_route_is_refused_without_side_effects() {
    let _home = Home::new();
    set_preservation(true);
    let live = format!(
        "profile = \"work\"\n{CODEX_USER_LIVE}\n[profiles.work]\nmodel_provider = \"ollama_local\"\n"
    );
    seed_codex(&live, None);
    let state = state_with(AppType::Codex, &codex_a_b(), "a").await;
    let mtime = fs::metadata(codex_config_path())
        .unwrap()
        .modified()
        .unwrap();

    let err = ProviderService::switch(&state, AppType::Codex, "b").expect_err("refused");
    assert!(err.to_string().contains("work"), "{err}");
    assert_eq!(codex_text(), live);
    assert_eq!(
        fs::metadata(codex_config_path())
            .unwrap()
            .modified()
            .unwrap(),
        mtime
    );
    assert_eq!(direct(&state, &AppType::Codex).as_deref(), Some("a"));
}

/// 生效的 profile 显式选了内置的 `openai`：和官方卡不写 model_provider 去的是同一个
/// 地方，切到官方卡不拒绝；切到第三方仍然拒绝。
#[tokio::test]
#[serial]
async fn codex_a_profile_selecting_the_built_in_openai_allows_the_official_card() {
    let _home = Home::new();
    set_preservation(true);
    let live = format!(
        "profile = \"work\"\n{CODEX_USER_LIVE}\n[profiles.work]\nmodel_provider = \"openai\"\n"
    );
    seed_codex(&live, Some(&chatgpt_login("acct")));
    let [a, b] = codex_a_b();
    let state = state_with(AppType::Codex, &[a, b, codex_official()], "a").await;

    ProviderService::switch(
        &state,
        AppType::Codex,
        crate::database::CODEX_OFFICIAL_PROVIDER_ID,
    )
    .expect("switch to official");
    let doc = codex_doc();
    assert!(doc.get("model_provider").is_none());
    assert_eq!(
        doc["profiles"]["work"]["model_provider"].as_str(),
        Some("openai")
    );

    let err = ProviderService::switch(&state, AppType::Codex, "b").expect_err("refused");
    assert!(err.to_string().contains("work"), "{err}");
}

#[tokio::test]
#[serial]
async fn codex_migration_retires_only_tables_cc_switch_wrote() {
    let _home = Home::new();
    set_preservation(true);
    // 旧版按行的 id 整份写进来的表：a（id 和地址都对得上 a 的行）、b 的地址被用户改过、
    // 被 profile 引用的 c、代理占位残留、用户自己的 ollama_local。
    let live = r#"model_provider = "a"
model = "gpt-a"

[model_providers.a]
name = "a"
base_url = "https://a.example/v1"
experimental_bearer_token = "sk-a"

[model_providers.b]
name = "b"
base_url = "https://my-own-b.example/v1"

[model_providers.c]
name = "c"
base_url = "https://c.example/v1"

[model_providers.deepseek]
name = "deepseek"
base_url = "http://127.0.0.1:15721/v1"
experimental_bearer_token = "PROXY_MANAGED"

[model_providers.ollama_local]
name = "Ollama"
base_url = "http://localhost:11434/v1"

[profiles.side]
model_provider = "c"
"#;
    seed_codex(live, None);
    let [a, b] = codex_a_b();
    let c = codex_row("c", "https://c.example/v1", "");
    let state = state_with(AppType::Codex, &[a, b, c], "a").await;

    ProviderService::switch(&state, AppType::Codex, "b").expect("switch to b");
    let text = codex_text();
    let providers = codex_doc()["model_providers"].as_table().unwrap().clone();
    assert!(!providers.contains_key("a"), "provably ours: {text}");
    assert!(
        !providers.contains_key("deepseek"),
        "placeholder leftover: {text}"
    );
    assert!(
        providers.contains_key("b"),
        "address differs, not provably ours"
    );
    assert!(providers.contains_key("c"), "a profile still selects it");
    assert!(
        providers.contains_key("ollama_local"),
        "the user's own table"
    );
    assert!(!text.contains("sk-a"), "{text}");
}

#[tokio::test]
#[serial]
async fn codex_switch_crash_rolls_every_file_forward() {
    // 官方 → b：config.toml 和模型目录一起提交，原生登录不参与事务。
    for point in ["published:0", "published:1", "target"] {
        // 每个故障点从独立夹具开始；复用首轮目录会让后续目录写入变成 no-op，
        // 此时事务只有一个待发布文件，published:1 根本不会触发。
        let _home = Home::new();
        set_preservation(false);
        seed_codex(CODEX_USER_LIVE, Some(&chatgpt_login("acct")));
        let [a, mut b] = codex_a_b();
        b.settings_config["modelCatalog"] = json!({ "models": [{ "model": "gpt-b" }] });
        let state = state_with(AppType::Codex, &[a, b, codex_official()], "a").await;
        ProviderService::switch(
            &state,
            AppType::Codex,
            crate::database::CODEX_OFFICIAL_PROVIDER_ID,
        )
        .expect("reset to official");
        assert!(codex_auth_path().exists(), "{point}: login restored");
        assert!(
            !crate::codex_config::get_codex_model_catalog_path().exists(),
            "{point}: fresh catalog must participate in publication"
        );
        failpoint::crash_at(Some(point));
        let crashed = ProviderService::switch(&state, AppType::Codex, "b");
        failpoint::crash_at(None);
        assert!(crashed.is_err(), "{point}");

        crate::mode::operation::recover_on_startup(&state.db);
        assert_eq!(
            codex_login_on_disk(),
            chatgpt_login("acct"),
            "{point}: native login preserved"
        );
        assert_eq!(codex_doc()["model"].as_str(), Some("gpt-b"), "{point}");
        assert!(
            crate::codex_config::get_codex_model_catalog_path().exists(),
            "{point}: catalog written"
        );
        assert_eq!(
            direct(&state, &AppType::Codex).as_deref(),
            Some("b"),
            "{point}"
        );
    }
}

#[tokio::test]
#[serial]
async fn codex_preservation_off_gives_the_login_back_on_the_way_to_official() {
    let _home = Home::new();
    set_preservation(false);
    seed_codex("", Some(&chatgpt_login("acct")));
    let [a, b] = codex_a_b();
    let official = codex_official();
    let state = state_with(AppType::Codex, &[a, b, official.clone()], &official.id).await;
    let login = || -> Option<Value> {
        fs::read(codex_auth_path())
            .ok()
            .map(|bytes| serde_json::from_slice(&bytes).unwrap())
    };

    ProviderService::switch(&state, AppType::Codex, "a").expect("to a");
    assert_eq!(
        login(),
        Some(chatgpt_login("acct")),
        "source selection preserves the native login"
    );
    ProviderService::switch(&state, AppType::Codex, "b").expect("to b");
    ProviderService::switch(&state, AppType::Codex, &official.id).expect("to official");
    assert_eq!(
        login(),
        Some(chatgpt_login("acct")),
        "the same login comes back"
    );
    let row = state
        .db
        .get_provider_by_id(&official.id, "codex")
        .unwrap()
        .unwrap();
    assert_eq!(
        row.settings_config["auth"],
        json!({}),
        "the login never goes into the row (it would sync to the cloud)"
    );

    // 在官方卡上登出后切走再切回：保持登出。
    fs::remove_file(codex_auth_path()).unwrap();
    ProviderService::switch(&state, AppType::Codex, "a").expect("to a");
    ProviderService::switch(&state, AppType::Codex, &official.id).expect("to official");
    assert_eq!(login(), None, "logging out sticks");
}

fn codex_login_on_disk() -> Value {
    crate::config::read_json_file(&codex_auth_path()).unwrap()
}

/// 官方 → a：发布 config.toml 后失败；原生登录不变，指针尚未落定。
async fn codex_switch_interrupted_after_auth_json() -> (AppState, Provider) {
    set_preservation(false);
    seed_codex(CODEX_USER_LIVE, Some(&chatgpt_login("acct")));
    let [a, b] = codex_a_b();
    let official = codex_official();
    let state = state_with(AppType::Codex, &[a, b, official.clone()], &official.id).await;
    ProviderService::switch(&state, AppType::Codex, &official.id).expect("official");
    failpoint::crash_at(Some("published:0"));
    let failed = ProviderService::switch(&state, AppType::Codex, "a");
    failpoint::crash_at(None);
    assert!(failed.is_err());
    assert!(
        codex_auth_path().exists(),
        "source selection preserves auth.json"
    );
    assert_eq!(
        direct(&state, &AppType::Codex).as_deref(),
        Some(official.id.as_str())
    );
    (state, official)
}

#[tokio::test]
#[serial]
async fn codex_a_retry_after_a_failed_switch_finishes_it_first() {
    let _home = Home::new();
    let (state, official) = codex_switch_interrupted_after_auth_json().await;

    // 重试切到 b：先补完到 a，再依据已落定的配置和指针切换。
    ProviderService::switch(&state, AppType::Codex, "b").expect("retry");
    assert_eq!(direct(&state, &AppType::Codex).as_deref(), Some("b"));
    assert_eq!(codex_doc()["model"].as_str(), Some("gpt-b"));
    ProviderService::switch(&state, AppType::Codex, &official.id).expect("to official");
    assert_eq!(codex_login_on_disk(), chatgpt_login("acct"));
}

#[tokio::test]
#[serial]
async fn codex_an_interrupted_switch_keeps_the_login_when_codex_changed_config_toml() {
    let _home = Home::new();
    let (state, official) = codex_switch_interrupted_after_auth_json().await;
    // 补完之前 Codex 自己改了 config.toml（信任了一个新项目）。
    let mut text = codex_text();
    text.push_str("\n[projects.\"/new\"]\ntrust_level = \"trusted\"\n");
    fs::write(codex_config_path(), &text).unwrap();

    crate::mode::operation::recover_on_startup(&state.db);
    assert_eq!(
        direct(&state, &AppType::Codex).as_deref(),
        Some("a"),
        "the pointer follows the config already published"
    );
    assert_eq!(codex_text(), text, "Codex's own change is left alone");
    ProviderService::switch(&state, AppType::Codex, &official.id).expect("to official");
    assert_eq!(
        codex_login_on_disk(),
        chatgpt_login("acct"),
        "the native login was never moved"
    );
}

/// 配置发布后、补完指针前，Codex 写入了新的原生登录：pending 只前滚配置状态，
/// 不创建登录暂存，也不覆盖新登录。
#[tokio::test]
#[serial]
async fn codex_an_interrupted_switch_keeps_the_stash_when_the_published_file_changed_again() {
    let _home = Home::new();
    let (state, _official) = codex_switch_interrupted_after_auth_json().await;
    fs::write(codex_auth_path(), chatgpt_login("other").to_string()).unwrap();

    crate::mode::operation::recover_on_startup(&state.db);
    assert_eq!(direct(&state, &AppType::Codex).as_deref(), Some("a"));
    assert_eq!(codex_doc()["model"].as_str(), Some("gpt-a"));
    assert!(
        !DeviceStore::for_device()
            .file("codex-login-stash.json")
            .exists(),
        "source switching does not create an account stash"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(codex_auth_path()).unwrap()).unwrap(),
        chatgpt_login("other")
    );
}

#[tokio::test]
#[serial]
async fn codex_an_unreadable_login_stash_is_never_overwritten() {
    let _home = Home::new();
    set_preservation(false);
    seed_codex(CODEX_USER_LIVE, Some(&chatgpt_login("acct")));
    let stash = DeviceStore::for_device().file("codex-login-stash.json");
    fs::create_dir_all(stash.parent().unwrap()).unwrap();
    let broken = br#"{"logins":{"account:old":{"tokens":{"refresh_token":"salvageable"}}},"#;
    fs::write(&stash, broken).unwrap();
    let [a, b] = codex_a_b();
    let official = codex_official();
    let state = state_with(AppType::Codex, &[a, b, official.clone()], &official.id).await;

    // 来源切换不读写登录暂存；损坏的旧暂存保持原样。
    ProviderService::switch(&state, AppType::Codex, "a")
        .expect("source switch does not own the stash");
    assert_eq!(fs::read(&stash).unwrap(), broken);
    assert_eq!(codex_login_on_disk(), chatgpt_login("acct"));
    assert_eq!(codex_doc()["model"].as_str(), Some("gpt-a"));

    // 用不着暂存的切换照常。
    fs::remove_file(codex_auth_path()).unwrap();
    ProviderService::switch(&state, AppType::Codex, "b").expect("nothing to stash");
    assert_eq!(fs::read(&stash).unwrap(), broken);
}

#[tokio::test]
#[serial]
async fn codex_official_routes_for_different_accounts_swap_the_login() {
    let _home = Home::new();
    set_preservation(true);
    seed_codex("", Some(&chatgpt_login("acct-a")));
    // 两张官方卡仍带着旧版回填的账号快照；选择来源不能回放这些历史凭据。
    let official = |id: &str| {
        let mut row = Provider::with_id(
            id.to_string(),
            id.to_uppercase(),
            json!({ "auth": chatgpt_login(id), "config": "" }),
            None,
        );
        row.category = Some("official".to_string());
        row
    };
    let state = state_with(
        AppType::Codex,
        &[official("acct-a"), official("acct-b")],
        "acct-a",
    )
    .await;
    let account = || codex_login_on_disk()["tokens"]["account_id"].clone();
    ProviderService::switch(&state, AppType::Codex, "acct-a").expect("direct a");
    assert_eq!(account(), json!("acct-a"));
    ProviderService::switch(&state, AppType::Codex, "acct-b").expect("direct b");
    assert_eq!(
        account(),
        json!("acct-a"),
        "selecting an official source does not switch native accounts"
    );
    ProviderService::switch(&state, AppType::Codex, "acct-a").expect("direct a again");

    enter(&state, &AppType::Codex, false).await.expect("enter");
    switch_route(&state, &AppType::Codex, "acct-b")
        .await
        .expect("route to b");
    assert_eq!(
        account(),
        json!("acct-a"),
        "proxy routing does not switch native accounts"
    );
    switch_route(&state, &AppType::Codex, "acct-a")
        .await
        .expect("route back to a");
    assert_eq!(account(), json!("acct-a"));
    exit(&state, &AppType::Codex).await.expect("exit");
}

#[tokio::test]
#[serial]
async fn claude_a_retry_after_a_failed_switch_removes_the_failed_targets_exclusive_fields() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let a = claude("a", "https://a.example", json!({}));
    let b = claude(
        "b",
        "https://b.example",
        json!({ "CLAUDE_CODE_DISABLE_ARTIFACT": "1" }),
    );
    let c = claude("c", "https://c.example", json!({}));
    let state = state_with(AppType::Claude, &[a, b, c], "a").await;

    // 切到 b：settings.json 已经写好，指针落定前失败。
    failpoint::crash_at(Some("published:0"));
    let failed = ProviderService::switch(&state, AppType::Claude, "b");
    failpoint::crash_at(None);
    assert!(failed.is_err());
    assert_eq!(settings()["env"]["CLAUDE_CODE_DISABLE_ARTIFACT"], "1");
    assert_eq!(direct(&state, &AppType::Claude).as_deref(), Some("a"));

    // 重试切到 c：先补完到 b，再按 b 删它带进来的独有字段。
    ProviderService::switch(&state, AppType::Claude, "c").expect("retry");
    assert_eq!(direct(&state, &AppType::Claude).as_deref(), Some("c"));
    let env = &settings()["env"];
    assert_eq!(env["ANTHROPIC_BASE_URL"], "https://c.example");
    assert!(env.get("CLAUDE_CODE_DISABLE_ARTIFACT").is_none(), "{env}");
}

#[tokio::test]
#[serial]
async fn codex_keyring_logins_keep_requires_openai_auth_on_the_preservation_setting() {
    let _home = Home::new();
    for preserve in [true, false] {
        set_preservation(preserve);
        seed_codex("cli_auth_credentials_store = \"keyring\"\n", None);
        let state = state_with(AppType::Codex, &codex_a_b(), "a").await;
        ProviderService::switch(&state, AppType::Codex, "b").expect("to b");
        let doc = codex_doc();
        assert_eq!(
            doc["model_providers"]["custom"]["requires_openai_auth"].as_bool(),
            Some(true),
            "the login lives in the keyring, auth.json says nothing (preserve={preserve})"
        );
        assert_eq!(doc["cli_auth_credentials_store"].as_str(), Some("keyring"));
    }
}

#[tokio::test]
#[serial]
async fn codex_route_switch_with_the_same_contract_leaves_the_client_files_alone() {
    let _home = Home::new();
    set_preservation(true);
    seed_codex(CODEX_USER_LIVE, None);
    // b、c 在客户端看来一样（同一个模型名，没有独有字段），只是上游和 Key 不同。
    let [a, b] = codex_a_b();
    let mut c = codex_row("c", "https://c.example/v1", "");
    c.settings_config["config"] = json!(c.settings_config["config"]
        .as_str()
        .unwrap()
        .replace("gpt-c", "gpt-b"));
    // d 和 b 只差模型名。
    let d = codex_row("d", "https://d.example/v1", "");
    let state = state_with(AppType::Codex, &[a, b, c, d], "b").await;
    enter(&state, &AppType::Codex, false).await.expect("enter");
    let entered = codex_text();
    assert!(entered.contains(PROXY_TOKEN_PLACEHOLDER), "{entered}");
    assert!(!entered.contains("sk-b"), "{entered}");
    let mtime = fs::metadata(codex_config_path())
        .unwrap()
        .modified()
        .unwrap();

    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(codex_config_path(), fs::Permissions::from_mode(0o000)).unwrap();
    }
    ProviderService::switch(&state, AppType::Codex, "c").expect("switch route");
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(codex_config_path(), fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert_eq!(codex_text(), entered);
    assert_eq!(
        fs::metadata(codex_config_path())
            .unwrap()
            .modified()
            .unwrap(),
        mtime
    );
    assert_eq!(in_use(&state, &AppType::Codex).as_deref(), Some("c"));

    // 换到只有模型名不同的 d：契约变了，客户端先改写。
    ProviderService::switch(&state, AppType::Codex, "d").expect("route to d");
    assert_eq!(codex_doc()["model"].as_str(), Some("gpt-d"));
    // 换到独有字段也不同的 a：同样改写。
    ProviderService::switch(&state, AppType::Codex, "a").expect("route to a");
    assert_eq!(codex_doc()["model"].as_str(), Some("gpt-a"));
    assert_eq!(direct(&state, &AppType::Codex).as_deref(), Some("b"));

    exit(&state, &AppType::Codex).await.expect("exit");
    let back = codex_text();
    assert_eq!(codex_doc()["model"].as_str(), Some("gpt-b"));
    assert!(
        back.contains("sk-b") && !back.contains(PROXY_TOKEN_PLACEHOLDER),
        "{back}"
    );
    assert_eq!(codex_user_parts(&back).len(), 6, "{back}");
}
