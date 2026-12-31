#![cfg(test)]
use super::*;

// ===== Grok Build =====

const GROK_USER_LIVE: &str = "# mine\n[ui]\ntheme = \"dark\"\n\n[model.mine]\nmodel = \"m\"\nname = \"Mine\"\n\n[mcp_servers.fs]\ncommand = \"fs\"\n";

fn grok_path() -> std::path::PathBuf {
    crate::grok_config::get_grok_config_path()
}

fn seed_grok(text: &str) {
    fs::create_dir_all(grok_path().parent().unwrap()).unwrap();
    fs::write(grok_path(), text).unwrap();
}

fn grok_text() -> String {
    fs::read_to_string(grok_path()).unwrap()
}

fn grok_doc() -> toml::Table {
    toml::from_str(&grok_text()).unwrap()
}

/// live 里的 `[model.*]` 表名（排好序）。
fn grok_tables() -> Vec<String> {
    grok_doc()
        .get("model")
        .and_then(|model| model.as_table())
        .map(|tables| tables.keys().cloned().collect())
        .unwrap_or_default()
}

fn grok_row(id: &str, table: &str, extra: &str) -> Provider {
    Provider::with_id(
        id.to_string(),
        id.to_uppercase(),
        json!({ "config": format!(
            "[models]\ndefault = \"{table}\"\n\n[model.\"{table}\"]\nmodel = \"{id}-model\"\nname = \"{id}\"\nbase_url = \"https://{id}.example/v1\"\napi_key = \"key-{id}\"\napi_backend = \"responses\"\ncontext_window = 500000\n{extra}"
        ) }),
        None,
    )
}

fn grok_official() -> Provider {
    let mut official = Provider::with_id(
        "grok-official".to_string(),
        "Grok Official".to_string(),
        json!({ "config": "" }),
        None,
    );
    official.category = Some("official".to_string());
    official
}

#[tokio::test]
#[serial]
async fn grok_switch_deletes_the_written_table_even_after_the_client_changed_the_default() {
    let _home = Home::new();
    seed_grok(GROK_USER_LIVE);
    let state = state_with(
        AppType::GrokBuild,
        &[grok_row("a", "grok-4.5", ""), grok_official()],
        "grok-official",
    )
    .await;

    ProviderService::switch(&state, AppType::GrokBuild, "a").expect("to a");
    assert_eq!(grok_doc()["models"]["default"].as_str(), Some("grok-4.5"));
    assert_eq!(grok_tables(), vec!["grok-4.5", "mine"]);

    // Grok 的 /settings 把默认模型改成了内置的 grok-4.6。
    let changed = grok_text().replace("default = \"grok-4.5\"", "default = \"grok-4.6\"");
    fs::write(grok_path(), changed).unwrap();

    ProviderService::switch(&state, AppType::GrokBuild, "grok-official").expect("to official");
    assert_eq!(grok_tables(), vec!["mine"], "{}", grok_text());
    assert!(grok_doc().get("models").is_none(), "{}", grok_text());
    assert!(grok_text().starts_with("# mine\n[ui]\ntheme = \"dark\"\n"));

    // 切回去照样能用。
    ProviderService::switch(&state, AppType::GrokBuild, "a").expect("back to a");
    assert_eq!(grok_tables(), vec!["grok-4.5", "mine"]);
}

#[tokio::test]
#[serial]
async fn grok_table_keys_follow_the_provider_and_renames_replace_the_old_table() {
    let _home = Home::new();
    seed_grok(GROK_USER_LIVE);
    let state = state_with(
        AppType::GrokBuild,
        &[
            grok_row("a", "grok-4.5", "reasoning_summary = \"none\"\n"),
            grok_row("b", "b", ""),
        ],
        "b",
    )
    .await;

    ProviderService::switch(&state, AppType::GrokBuild, "a").expect("to a");
    assert_eq!(
        grok_doc()["model"]["grok-4.5"]["reasoning_summary"].as_str(),
        Some("none")
    );
    ProviderService::switch(&state, AppType::GrokBuild, "b").expect("to b");
    assert_eq!(grok_tables(), vec!["b", "mine"]);
    assert!(
        !grok_text().contains("reasoning_summary"),
        "{}",
        grok_text()
    );

    // 编辑当前供应商、把表名从 b 改成 grok-4.6：live 里只剩新表。
    let mut b = state
        .db
        .get_provider_by_id("b", "grokbuild")
        .unwrap()
        .unwrap();
    b.settings_config = grok_row("b", "grok-4.6", "").settings_config;
    ProviderService::update(&state, AppType::GrokBuild, Some("b"), b).expect("rename");
    assert_eq!(grok_tables(), vec!["grok-4.6", "mine"]);
    assert_eq!(grok_doc()["models"]["default"].as_str(), Some("grok-4.6"));
}

#[tokio::test]
#[serial]
async fn grok_without_a_write_record_infers_the_table_an_older_version_wrote() {
    let _home = Home::new();
    // 旧版把 a 的行整份写进了 live：新版没有写入记录。
    let a = grok_row("a", "grok-4.5", "");
    let old = format!(
        "{}\n{}",
        a.settings_config["config"].as_str().unwrap(),
        GROK_USER_LIVE
    );
    seed_grok(&old);
    let state = state_with(AppType::GrokBuild, &[a, grok_row("b", "b", "")], "a").await;

    ProviderService::switch(&state, AppType::GrokBuild, "b").expect("to b");
    assert_eq!(grok_tables(), vec!["b", "mine"], "{}", grok_text());
    assert_eq!(
        state::written(&DeviceStore::for_device(), "grokbuild")
            .unwrap()
            .unwrap()
            .tables,
        vec!["b".to_string()]
    );
}

#[tokio::test]
#[serial]
async fn grok_proxy_writes_the_route_table_through_the_engine() {
    let _home = Home::new();
    seed_grok(GROK_USER_LIVE);
    let state = state_with(
        AppType::GrokBuild,
        &[
            grok_row("a", "grok-4.5", ""),
            grok_row("b", "b", ""),
            grok_official(),
        ],
        "a",
    )
    .await;
    ProviderService::switch(&state, AppType::GrokBuild, "a").expect("direct a");

    enter(&state, &AppType::GrokBuild, false)
        .await
        .expect("enter");
    let proxy_url = state.proxy_service.build_proxy_urls().await.unwrap().0;
    let doc = grok_doc();
    let table = &doc["model"]["grok-4.5"];
    assert_eq!(table["api_key"].as_str(), Some(PROXY_TOKEN_PLACEHOLDER));
    assert_eq!(
        table["base_url"].as_str(),
        Some(format!("{proxy_url}/grokbuild/v1").as_str())
    );

    // 换一家表名不同的路由：旧的代理表按写入记录删掉。
    ProviderService::switch(&state, AppType::GrokBuild, "b").expect("route to b");
    assert_eq!(grok_tables(), vec!["b", "mine"]);
    assert!(
        ProviderService::switch(&state, AppType::GrokBuild, "grok-official").is_err(),
        "the official account cannot be routed"
    );

    exit(&state, &AppType::GrokBuild).await.expect("exit");
    assert_eq!(grok_tables(), vec!["grok-4.5", "mine"]);
    assert_eq!(
        grok_doc()["model"]["grok-4.5"]["api_key"].as_str(),
        Some("key-a")
    );
    assert!(grok_text().contains("[mcp_servers.fs]"));
}

#[tokio::test]
#[serial]
async fn grok_switch_crash_rolls_forward_with_the_write_record() {
    let _home = Home::new();
    seed_grok(GROK_USER_LIVE);
    let state = state_with(
        AppType::GrokBuild,
        &[grok_row("a", "grok-4.5", ""), grok_row("b", "b", "")],
        "a",
    )
    .await;
    ProviderService::switch(&state, AppType::GrokBuild, "a").expect("direct a");

    for point in ["published:0", "target"] {
        ProviderService::switch(&state, AppType::GrokBuild, "a").expect("reset");
        failpoint::crash_at(Some(point));
        let crashed = ProviderService::switch(&state, AppType::GrokBuild, "b");
        failpoint::crash_at(None);
        assert!(crashed.is_err(), "{point}");

        crate::mode::operation::recover_on_startup(&state.db);
        assert_eq!(grok_tables(), vec!["b", "mine"], "{point}");
        assert_eq!(direct(&state, &AppType::GrokBuild).as_deref(), Some("b"));
        assert_eq!(
            state::written(&DeviceStore::for_device(), "grokbuild")
                .unwrap()
                .unwrap()
                .tables,
            vec!["b".to_string()],
            "{point}"
        );
    }
}

#[tokio::test]
#[serial]
async fn grok_editor_saves_the_table_to_the_row_and_global_edits_to_live() {
    let _home = Home::new();
    seed_grok(GROK_USER_LIVE);
    let state = state_with(
        AppType::GrokBuild,
        &[grok_row("a", "grok-4.5", ""), grok_row("b", "b", "")],
        "a",
    )
    .await;
    ProviderService::switch(&state, AppType::GrokBuild, "a").expect("direct a");

    let a = state
        .db
        .get_provider_by_id("a", "grokbuild")
        .unwrap()
        .unwrap();
    let view = ProviderService::editor_view(&state, AppType::GrokBuild, &a.settings_config, None)
        .expect("view");
    let shown = view.settings["config"].as_str().unwrap().to_string();
    assert!(
        shown.contains("[model.mine]") && shown.contains("key-a"),
        "{shown}"
    );

    let edited = shown
        .replace("theme = \"dark\"", "theme = \"light\"")
        .replace("a-model", "a-model-2");
    let mut row = a.clone();
    row.settings_config = json!({ "config": edited });
    ProviderService::update_from_editor(
        &state,
        AppType::GrokBuild,
        Some("a"),
        row,
        Some(crate::services::provider::EditorSave {
            base: view.settings,
            draft: None,
            on_conflict: Default::default(),
        }),
    )
    .expect("save");

    let doc = grok_doc();
    assert_eq!(doc["ui"]["theme"].as_str(), Some("light"));
    assert_eq!(
        doc["model"]["grok-4.5"]["model"].as_str(),
        Some("a-model-2")
    );
    let saved = state
        .db
        .get_provider_by_id("a", "grokbuild")
        .unwrap()
        .unwrap();
    let row_text = saved.settings_config["config"].as_str().unwrap();
    assert!(row_text.contains("a-model-2"), "{row_text}");
    assert!(
        !row_text.contains("[ui]") && !row_text.contains("[model.mine]"),
        "{row_text}"
    );
}

#[tokio::test]
#[serial]
async fn grok_add_dialog_first_provider_records_the_written_table() {
    let _home = Home::new();
    seed_grok(GROK_USER_LIVE);
    let state = state_without_providers().await;

    let draft = grok_row("a", "grok-4.5", "");
    let view =
        ProviderService::editor_view(&state, AppType::GrokBuild, &draft.settings_config, None)
            .expect("view a");
    let shown = view.settings["config"].as_str().unwrap().to_string();
    assert!(
        shown.contains("[model.mine]") && shown.contains("key-a"),
        "{shown}"
    );
    let edited = json!({ "config": shown.replace("theme = \"dark\"", "theme = \"light\"") });
    add_from_editor(&state, AppType::GrokBuild, draft, edited, view.settings).expect("add a");

    let doc = grok_doc();
    assert_eq!(doc["ui"]["theme"].as_str(), Some("light"));
    assert_eq!(doc["models"]["default"].as_str(), Some("grok-4.5"));
    assert_eq!(grok_tables(), vec!["grok-4.5", "mine"]);
    let written = crate::mode::state::written(&DeviceStore::for_device(), "grokbuild")
        .unwrap()
        .expect("write record");
    assert_eq!(written.tables, vec!["grok-4.5".to_string()]);
    let a = state
        .db
        .get_provider_by_id("a", "grokbuild")
        .unwrap()
        .unwrap();
    let row_text = a.settings_config["config"].as_str().unwrap();
    assert!(
        !row_text.contains("[ui]") && !row_text.contains("[model.mine]"),
        "{row_text}"
    );

    // 第二个新增的供应商不动 live 的关键字段。
    let draft = grok_row("b", "b", "");
    let view =
        ProviderService::editor_view(&state, AppType::GrokBuild, &draft.settings_config, None)
            .expect("view b");
    let edited = view.settings.clone();
    add_from_editor(&state, AppType::GrokBuild, draft, edited, view.settings).expect("add b");
    assert_eq!(grok_doc()["models"]["default"].as_str(), Some("grok-4.5"));
    assert_eq!(grok_tables(), vec!["grok-4.5", "mine"]);
}
