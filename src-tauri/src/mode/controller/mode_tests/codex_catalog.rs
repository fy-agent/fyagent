#![cfg(test)]
use super::*;

#[tokio::test]
#[serial]
async fn codex_stack_catalog_resolves_protected_member_credentials() {
    let _home = Home::new();
    seed_codex("approval_policy = \"on-request\"\n", None);
    let mut rows = [
        codex_native("a", "https://a.example/v1", "", None),
        codex_native("b", "https://b.example/v1", "", None),
    ];
    for row in &mut rows {
        // The real add-provider form sets this flag; save moves its key into SecretRef.
        row.settings_config["config"] = json!(format!(
            "{}requires_openai_auth = true\n",
            row.settings_config["config"].as_str().unwrap()
        ));
        row.settings_config["modelCatalog"] =
            json!({ "models": [{ "model": format!("gpt-{}", row.id) }] });
    }
    let state = state_with(AppType::Codex, &rows, "a").await;
    for id in ["a", "b"] {
        let stored = state.db.get_provider_by_id(id, "codex").unwrap().unwrap();
        assert!(stored.settings_config["credentialRef"].is_string());
        assert!(!stored
            .settings_config
            .to_string()
            .contains(&format!("sk-{id}")));
    }

    enter(&state, &AppType::Codex, true).await.unwrap();
    let members = set_codex_member(&state, "b", true).await;
    assert_eq!(members[1].model_ids, ["ccs-b/gpt-b"]);
    let catalog = codex_catalog();
    let slugs: Vec<_> = catalog["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|model| model["slug"].as_str().unwrap())
        .collect();
    assert_eq!(slugs, ["gpt-a", "ccs-b/gpt-b"]);
    let exported = catalog.to_string();
    assert!(!exported.contains("sk-a") && !exported.contains("sk-b"));
    assert!(!exported.contains("credentialRef"));
    exit(&state, &AppType::Codex).await.unwrap();
}

#[tokio::test]
#[serial]
async fn codex_stack_models_join_the_catalog_and_leave_with_it() {
    let _home = Home::new();
    seed_codex("approval_policy = \"on-request\"\n", None);
    let state = state_with(AppType::Codex, &codex_stack_rows(), "a").await;
    enter(&state, &AppType::Codex, true).await.expect("enter");
    let plain_text = codex_text();
    let plain_contract = mode(&AppType::Codex).contract.unwrap();
    assert_eq!(
        codex_doc()["model_context_window"].as_integer(),
        Some(200000)
    );

    // 默认那家（a）在名单最前面，不发布。
    let views = set_codex_member(&state, "deepseek", true).await;
    assert!(views[0].route);
    assert_eq!(views[1].model_ids, vec!["ccs-deepseek/deepseek-v4-pro"]);
    let doc = codex_doc();
    assert_eq!(
        doc["model"].as_str(),
        Some("gpt-a"),
        "the route keeps the default model"
    );
    assert_eq!(
        doc["model_catalog_json"].as_str(),
        Some(crate::codex_config::FYAGENT_CODEX_MODEL_CATALOG_FILENAME)
    );
    // 窗口类全局键会覆盖每一行，改写进路由那家自己的行。
    assert!(doc.get("model_context_window").is_none(), "{doc:?}");
    assert!(
        doc.get("model_auto_compact_token_limit").is_none(),
        "{doc:?}"
    );

    let catalog = codex_catalog();
    let models = catalog["models"].as_array().unwrap();
    let slugs: Vec<&str> = models.iter().map(|m| m["slug"].as_str().unwrap()).collect();
    assert_eq!(slugs, vec!["gpt-a", "ccs-deepseek/deepseek-v4-pro"]);
    let (route, stacked) = (&models[0], &models[1]);
    assert_eq!(route["priority"], 1);
    assert_eq!(route["context_window"], 200000);
    assert_eq!(route["auto_compact_token_limit"], 150000);
    // 路由那家的行保持模板的值（这里模板没有），加进第一家不会让路由上的会话被压缩。
    assert_eq!(route["comp_hash"], Value::Null);
    assert_eq!(stacked["priority"], 2);
    assert_eq!(stacked["display_name"], "DeepSeek V4 Pro（DEEPSEEK）");
    // DeepSeek 官方目录的 "3000" 不带过来，窗口按它自己的行算。
    assert_eq!(stacked["comp_hash"], "fyagent");
    let window = stacked["context_window"].as_u64().unwrap();
    assert_eq!(
        stacked["auto_compact_token_limit"].as_u64(),
        Some(window * 9 / 10)
    );

    // 没有配置模型目录的行只发布它的 `model`。
    let views = set_codex_member(&state, "zhipu", true).await;
    assert_eq!(views[2].model_ids, vec!["ccs-zhipu/gpt-zhipu"]);
    let slugs: Vec<String> = codex_catalog()["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["slug"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        slugs,
        vec![
            "gpt-a",
            "ccs-deepseek/deepseek-v4-pro",
            "ccs-zhipu/gpt-zhipu"
        ]
    );

    // 只剩默认那家：config.toml 和契约回到没有 Stack 模型时的样子。
    set_codex_member(&state, "deepseek", false).await;
    set_codex_member(&state, "zhipu", false).await;
    assert_eq!(codex_text(), plain_text);
    assert_eq!(mode(&AppType::Codex).contract.unwrap(), plain_contract);

    exit(&state, &AppType::Codex).await.expect("exit");
    assert!(!state
        .proxy_service
        .live_has_proxy_placeholder(&AppType::Codex));
}

/// 路由那家自己管理模型目录文件：Stack 模型发布不了，名单照存，结果带提示而不是静默成功。
#[tokio::test]
#[serial]
async fn codex_route_with_its_own_catalog_reports_stack_models_unpublished() {
    let _home = Home::new();
    seed_codex("", None);
    let [_, deepseek, zhipu] = codex_stack_rows();
    let route = codex_native(
        "a",
        "https://a.example/v1",
        "model_catalog_json = \"/opt/team/models.json\"\n",
        None,
    );
    let state = state_with(AppType::Codex, &[route, deepseek, zhipu], "a").await;
    enter(&state, &AppType::Codex, true).await.expect("enter");
    let plain_text = codex_text();

    let notice = set_stack_member(&state, &AppType::Codex, "deepseek", true)
        .await
        .expect("stack");
    assert_eq!(notice, Some("routeOwnsCatalog"));
    assert!(stack_state_of(&AppType::Codex).is_member("deepseek"));
    assert_eq!(codex_text(), plain_text, "nothing to publish");
    assert_eq!(
        stack_views(&state, &AppType::Codex).unwrap().notice,
        Some("routeOwnsCatalog")
    );

    // 名单清空后不再提示。
    let notice = set_stack_member(&state, &AppType::Codex, "deepseek", false)
        .await
        .expect("detach");
    assert_eq!(notice, None);
}

/// 假的进程表和时钟（见 `codex_client_catalog::Env`），结束时换回真的。
struct FakeClients {
    now_ms: Arc<std::sync::atomic::AtomicU64>,
    table: Arc<std::sync::Mutex<String>>,
}

impl FakeClients {
    const START_MS: u64 = 1_800_000_000_000;

    fn install() -> Self {
        let now_ms = Arc::new(std::sync::atomic::AtomicU64::new(Self::START_MS));
        let table = Arc::new(std::sync::Mutex::new(String::new()));
        let (clock, rows) = (now_ms.clone(), table.clone());
        codex_client_catalog::set_test_env(codex_client_catalog::Env {
            process_table: Box::new(move || Some(rows.lock().unwrap().clone())),
            now_ms: Box::new(move || clock.load(std::sync::atomic::Ordering::SeqCst)),
            restart: Box::new(|_| Err("not in tests".to_string())),
        });
        Self { now_ms, table }
    }

    /// 桌面版的 app-server，已经跑了 `etime`（`ps` 的格式）。
    fn desktop_running_for(&self, etime: &str) {
        *self.table.lock().unwrap() = format!(
            "62347 {etime} /Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex -c features.code_mode_host=true app-server"
        );
    }

    fn advance(&self, ms: u64) {
        self.now_ms
            .fetch_add(ms, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Drop for FakeClients {
    fn drop(&mut self) {
        codex_client_catalog::reset_test_env();
    }
}

async fn stale_clients_of(state: &AppState) -> Option<codex_client_catalog::StaleClients> {
    stack_view_with_clients(state, &AppType::Codex)
        .await
        .expect("stack view")
        .stale_clients
}

/// 桌面版在目录变化之前启动：Stack 视图带上 `staleClients`；之后启动的不算旧。路由模式、
/// 路由那家自己管理目录（Stack 模型本来就不发布）时不查。
#[tokio::test]
#[serial]
async fn codex_stack_view_reports_clients_on_an_old_catalog() {
    let _home = Home::new();
    let clients = FakeClients::install();
    seed_codex("", None);
    clients.desktop_running_for("10:00");
    let state = state_with(AppType::Codex, &codex_stack_rows(), "a").await;
    enter(&state, &AppType::Codex, true).await.expect("enter");
    set_codex_member(&state, "deepseek", true).await;
    assert_eq!(
        stale_clients_of(&state).await,
        Some(codex_client_catalog::StaleClients {
            daemon: false,
            others: true
        })
    );
    // 普通的 Stack 视图不读进程表。
    assert_eq!(
        stack_views(&state, &AppType::Codex).unwrap().stale_clients,
        None
    );

    // 桌面版重开之后启动：读到的正是现在这份目录。
    clients.advance(10_000);
    clients.desktop_running_for("00:05");
    assert_eq!(stale_clients_of(&state).await, None);

    // 目录又变了（再加一家）：刚才那个桌面版又旧了。
    clients.advance(10_000);
    set_codex_member(&state, "zhipu", true).await;
    clients.desktop_running_for("00:15");
    assert!(stale_clients_of(&state).await.is_some());

    // 换成路由模式：不是 Stack 模式，不查。
    enter(&state, &AppType::Codex, false)
        .await
        .expect("routing");
    clients.desktop_running_for("10:00");
    assert_eq!(stale_clients_of(&state).await, None);
}

#[tokio::test]
#[serial]
async fn codex_route_with_its_own_catalog_skips_the_client_check() {
    let _home = Home::new();
    let clients = FakeClients::install();
    seed_codex("", None);
    clients.desktop_running_for("10:00");
    let [_, deepseek, zhipu] = codex_stack_rows();
    let route = codex_native(
        "a",
        "https://a.example/v1",
        "model_catalog_json = \"/opt/team/models.json\"\n",
        None,
    );
    let state = state_with(AppType::Codex, &[route, deepseek, zhipu], "a").await;
    enter(&state, &AppType::Codex, true).await.expect("enter");
    set_codex_member(&state, "deepseek", true).await;
    let view = stack_view_with_clients(&state, &AppType::Codex)
        .await
        .unwrap();
    assert_eq!(view.notice, Some("routeOwnsCatalog"));
    assert_eq!(view.stale_clients, None);
}

/// 用户直接在 config.toml 里指定的模型目录：写入时照留，生成的目录不生效，同样要提示。
/// 手写进 config.toml 的指针挡不住聚合：进代理时按关键字段清掉，加进 Stack 后换上合并目录。
#[tokio::test]
#[serial]
async fn codex_a_hand_written_catalog_pointer_gives_way_to_the_stack_catalog() {
    let _home = Home::new();
    seed_codex("model_catalog_json = \"/work/global-models.json\"\n", None);
    let state = state_with(AppType::Codex, &codex_stack_rows(), "a").await;
    enter(&state, &AppType::Codex, true).await.expect("enter");
    assert!(
        codex_doc().get("model_catalog_json").is_none(),
        "{}",
        codex_text()
    );

    let notice = set_stack_member(&state, &AppType::Codex, "deepseek", true)
        .await
        .expect("stack");
    assert_eq!(notice, None);
    assert_eq!(
        codex_doc()["model_catalog_json"].as_str(),
        Some(crate::codex_config::FYAGENT_CODEX_MODEL_CATALOG_FILENAME)
    );
}

/// 提示上的「改用 CC Switch 的模型目录」：去掉路由那家行里的指针，契约带进 live 的那份
/// 跟着删掉，换上合并目录，不再提示。行里其余内容原样。
#[tokio::test]
#[serial]
async fn codex_adopting_the_catalog_drops_the_route_rows_own_pointer() {
    let _home = Home::new();
    seed_codex("", None);
    let [_, deepseek, zhipu] = codex_stack_rows();
    let route = codex_native(
        "a",
        "https://a.example/v1",
        "model_catalog_json = \"/opt/team/models.json\"\nmodel_verbosity = \"high\"\n",
        None,
    );
    let state = state_with(AppType::Codex, &[route, deepseek, zhipu], "a").await;
    enter(&state, &AppType::Codex, true).await.expect("enter");
    set_codex_member(&state, "deepseek", true).await;
    assert_eq!(
        codex_doc()["model_catalog_json"].as_str(),
        Some("/opt/team/models.json")
    );

    let notice = adopt_codex_stack_catalog(&state).await.expect("adopt");
    assert_eq!(notice, None);
    let row = state.db.get_provider_by_id("a", "codex").unwrap().unwrap();
    let row_config = row.settings_config["config"].as_str().unwrap();
    assert!(
        !row_config.contains("model_catalog_json") && row_config.contains("model_verbosity"),
        "{row_config}"
    );
    assert_eq!(
        codex_doc()["model_catalog_json"].as_str(),
        Some(crate::codex_config::FYAGENT_CODEX_MODEL_CATALOG_FILENAME)
    );
    let slugs: Vec<String> = codex_catalog()["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["slug"].as_str().unwrap().to_string())
        .collect();
    assert!(
        slugs.contains(&"ccs-deepseek/deepseek-v4-pro".to_string()),
        "{slugs:?}"
    );
    assert_eq!(stack_views(&state, &AppType::Codex).unwrap().notice, None);
}

/// 编辑器里的模型目录指针归这张卡：live 里手写的不显示、不收进行，保存当前卡时清掉；用户在
/// 编辑器里写的外来指针存进行、随卡写入；指向 CC Switch 目录的指针不存（由写入方决定）。
#[tokio::test]
#[serial]
async fn codex_editor_catalog_pointer_belongs_to_the_card() {
    let _home = Home::new();
    set_preservation(true);
    seed_codex(
        &format!("model_catalog_json = \"/work/mine.json\"\n{CODEX_USER_LIVE}"),
        None,
    );
    let state = state_with(AppType::Codex, &codex_a_b(), "a").await;
    let open = |id: &str| {
        let row = state.db.get_provider_by_id(id, "codex").unwrap().unwrap();
        let view = ProviderService::editor_view(&state, AppType::Codex, &row.settings_config, None)
            .expect("view");
        (row, view.settings)
    };
    let save = |mut row: Provider, edited: Value, base: Value| {
        row.settings_config = edited;
        ProviderService::update_from_editor(
            &state,
            AppType::Codex,
            None,
            row,
            Some(crate::services::provider::EditorSave {
                base,
                draft: None,
                on_conflict: Default::default(),
            }),
        )
    };
    let row_config = |id: &str| {
        state
            .db
            .get_provider_by_id(id, "codex")
            .unwrap()
            .unwrap()
            .settings_config["config"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let with_pointer = |base: &Value, pointer: &str| {
        let mut edited = base.clone();
        edited["config"] = json!(format!(
            "model_catalog_json = {pointer:?}\n{}",
            base["config"].as_str().unwrap()
        ));
        edited
    };
    let pointer = || {
        codex_doc()
            .get("model_catalog_json")
            .and_then(|value| value.as_str().map(str::to_string))
    };

    let (row, base) = open("a");
    assert!(
        !base["config"]
            .as_str()
            .unwrap()
            .contains("model_catalog_json"),
        "{base}"
    );
    save(row, base.clone(), base).expect("save as is");
    assert!(!row_config("a").contains("model_catalog_json"));
    assert_eq!(pointer(), None, "{}", codex_text());

    // 手写 CC Switch 自己的目录：a 没有模型映射，不生成目录，行里不存、live 里也不写。
    let ours = crate::codex_config::get_codex_model_catalog_path()
        .display()
        .to_string();
    let (row, base) = open("a");
    save(row, with_pointer(&base, &ours), base).expect("save ours");
    assert!(!row_config("a").contains("model_catalog_json"));
    assert_eq!(pointer(), None, "{}", codex_text());

    let (row, base) = open("b");
    save(row, with_pointer(&base, "/work/b.json"), base).expect("save b pointer");
    assert!(
        row_config("b").contains("model_catalog_json = \"/work/b.json\""),
        "{}",
        row_config("b")
    );
    ProviderService::switch(&state, AppType::Codex, "b").expect("to b");
    assert_eq!(pointer().as_deref(), Some("/work/b.json"));
    ProviderService::switch(&state, AppType::Codex, "a").expect("to a");
    assert_eq!(pointer(), None, "{}", codex_text());
}

/// 普通保存入口（不带编辑器底）改了 Stack 里那家的模型目录：合并目录跟着重算。
#[tokio::test]
#[serial]
async fn editing_an_stacked_codex_provider_rewrites_the_catalog() {
    let _home = Home::new();
    seed_codex("", None);
    let state = state_with(AppType::Codex, &codex_stack_rows(), "a").await;
    enter(&state, &AppType::Codex, true).await.expect("enter");
    set_codex_member(&state, "deepseek", true).await;

    let mut deepseek = state
        .db
        .get_provider_by_id("deepseek", "codex")
        .unwrap()
        .unwrap();
    deepseek.settings_config["modelCatalog"] = json!({ "models": [
        { "model": "deepseek-v5" }
    ]});
    ProviderService::update(&state, AppType::Codex, None, deepseek).expect("update deepseek");
    let slugs: Vec<String> = codex_catalog()["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["slug"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(slugs, vec!["gpt-a", "ccs-deepseek/deepseek-v5"]);
}

#[tokio::test]
#[serial]
async fn deleting_an_unused_stacked_codex_provider_rewrites_the_catalog() {
    let _home = Home::new();
    seed_codex("", None);
    let state = state_with(AppType::Codex, &codex_stack_rows(), "a").await;
    enter(&state, &AppType::Codex, true).await.expect("enter");
    set_codex_member(&state, "deepseek", true).await;
    set_codex_member(&state, "zhipu", true).await;

    assert_eq!(
        crate::settings::get_current_provider(&AppType::Codex).as_deref(),
        Some("a")
    );
    assert_eq!(
        state.db.get_current_provider("codex").unwrap().as_deref(),
        Some("a")
    );
    assert_eq!(
        stack_state_of(&AppType::Codex).members,
        vec!["a", "deepseek", "zhipu"]
    );
    assert_eq!(
        catalog_slugs(),
        vec![
            "gpt-a",
            "ccs-deepseek/deepseek-v4-pro",
            "ccs-zhipu/gpt-zhipu"
        ]
    );

    ProviderService::delete(&state, AppType::Codex, "deepseek").expect("delete deepseek");

    let stack = stack_state_of(&AppType::Codex);
    assert_eq!(stack.members, vec!["a", "zhipu"]);
    assert_eq!(stack.key_of("deepseek"), Some("deepseek"), "key 继续保留");
    assert_eq!(catalog_slugs(), vec!["gpt-a", "ccs-zhipu/gpt-zhipu"]);
    assert!(state
        .db
        .get_provider_by_id("deepseek", "codex")
        .unwrap()
        .is_none());
    assert_eq!(
        crate::settings::get_current_provider(&AppType::Codex).as_deref(),
        Some("a")
    );
    assert_eq!(
        state.db.get_current_provider("codex").unwrap().as_deref(),
        Some("a")
    );
}

#[tokio::test]
#[serial]
async fn codex_a_broken_stacked_provider_is_skipped_and_cannot_be_stacked() {
    let _home = Home::new();
    seed_codex("", None);
    let mut rows = codex_stack_rows().to_vec();
    let mut broken = codex_native("broken", "https://b.example/v1", "", None);
    broken.settings_config["config"] = json!("model = [\n");
    rows.push(broken);
    let state = state_with(AppType::Codex, &rows, "a").await;
    enter(&state, &AppType::Codex, true).await.expect("enter");

    // 配置解析不了的行不能加进 Stack，什么都不改。
    let error = set_stack_member(&state, &AppType::Codex, "broken", true)
        .await
        .unwrap_err();
    assert!(!error.partial);
    assert_eq!(stack_state_of(&AppType::Codex).members, vec!["a"]);

    // 加进 Stack 之后才坏掉（比如云同步直接换了行）：只跳过这一家，其余照常发布，
    // 重写和换路由都不受影响。
    set_codex_member(&state, "deepseek", true).await;
    set_codex_member(&state, "zhipu", true).await;
    assert_eq!(
        catalog_slugs(),
        vec![
            "gpt-a",
            "ccs-deepseek/deepseek-v4-pro",
            "ccs-zhipu/gpt-zhipu"
        ]
    );
    let mut zhipu = state
        .db
        .get_provider_by_id("zhipu", "codex")
        .unwrap()
        .unwrap();
    zhipu.settings_config["config"] = json!("model = [\n");
    // 注入已损坏的旧记录，绕过正常保存入口的 TOML 校验（与 state_with 一致）。
    state.db.save_provider_record("codex", &zhipu).unwrap();
    resync_route(&state, &AppType::Codex).await.expect("resync");
    assert_eq!(
        catalog_slugs(),
        vec!["gpt-a", "ccs-deepseek/deepseek-v4-pro"]
    );
    switch_route(&state, &AppType::Codex, "deepseek")
        .await
        .expect("switch route");
    assert_eq!(
        mode(&AppType::Codex).proxy_route.as_deref(),
        Some("deepseek")
    );
}

/// 行里的 TOML 坏在密钥那一行：解析诊断会带上这行原文，失败日志不能把它写进日志文件。
#[tokio::test]
#[serial]
async fn failure_logs_drop_the_config_line_a_broken_row_quotes() {
    let _home = Home::new();
    seed_codex("", None);
    let secret = "sk-review-only-secret";
    let mut rows = codex_stack_rows().to_vec();
    let mut broken = codex_native("broken", "https://b.example/v1", "", None);
    broken.settings_config["config"] =
        json!(format!("experimental_bearer_token = \"{secret}\" !\n"));
    rows.push(broken);
    let state = state_with(AppType::Codex, &rows, "a").await;

    let switch_error = ProviderService::switch(&state, AppType::Codex, "broken")
        .unwrap_err()
        .to_string();
    let enter_error = enter_with_route(&state, &AppType::Codex, false, Some("broken"))
        .await
        .unwrap_err();
    assert!(switch_error.contains("Codex 模型配置格式无效"));
    assert!(
        !switch_error.contains(secret),
        "source admission must redact the config"
    );
    assert!(
        enter_error.contains(secret),
        "the internal parser diagnostic exercises log redaction"
    );
    let logged = crate::error_for_log(&enter_error);
    assert!(!logged.contains(secret), "{logged}");
    assert!(logged.contains("line 1"), "{logged}");
    assert!(!crate::error_for_log(&switch_error).contains(secret));
}

#[tokio::test]
#[serial]
async fn codex_official_accounts_cannot_be_stacked() {
    let _home = Home::new();
    seed_codex("", None);
    let mut rows = codex_stack_rows().to_vec();
    rows.push(codex_official());
    let state = state_with(AppType::Codex, &rows, "a").await;
    let error = set_stack_member(
        &state,
        &AppType::Codex,
        crate::database::CODEX_OFFICIAL_PROVIDER_ID,
        true,
    )
    .await
    .expect_err("official");
    assert!(!error.partial);
    assert!(stack_state_of(&AppType::Codex).members.is_empty());
}
