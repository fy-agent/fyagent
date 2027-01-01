#![cfg(test)]
use super::*;

#[tokio::test]
#[serial]
async fn codex_editor_saves_key_fields_to_the_row_and_global_edits_to_live() {
    let _home = Home::new();
    set_preservation(true);
    seed_codex(CODEX_USER_LIVE, None);
    let state = state_with(AppType::Codex, &codex_a_b(), "a").await;
    let save = |id: &str, settings: Value, base: Value| {
        let mut row = state.db.get_provider_by_id(id, "codex").unwrap().unwrap();
        row.settings_config = settings;
        ProviderService::update_from_editor(
            &state,
            AppType::Codex,
            Some(id),
            row,
            Some(crate::services::provider::EditorSave {
                base,
                draft: None,
                on_conflict: Default::default(),
            }),
        )
    };

    // 编辑非当前的 b：显示的是切到 b 之后的 config.toml（Key 在输入框里，不在 TOML 里）。
    let b_row = state.db.get_provider_by_id("b", "codex").unwrap().unwrap();
    let view = ProviderService::editor_view(&state, AppType::Codex, &b_row.settings_config, None)
        .expect("view b");
    let shown = view.settings["config"].as_str().unwrap().to_string();
    assert!(
        shown.contains("gpt-b") && shown.contains("https://b.example/v1"),
        "{shown}"
    );
    assert!(!shown.contains("sk-b"), "{shown}");
    assert_eq!(codex_user_parts(&shown).len(), 6, "{shown}");

    let mut edited = view.settings.clone();
    edited["config"] = json!(
        shown
            .replace("\"on-request\"", "\"never\"")
            .replace("\"gpt-b\"", "\"gpt-b2\"")
            + "\n[mcp_servers.git]\ncommand = \"git\"\n"
    );
    save("b", edited, view.settings.clone()).expect("save b");
    let live = codex_text();
    assert!(
        live.contains("approval_policy = \"never\""),
        "global edit applied: {live}"
    );
    assert!(live.contains("[mcp_servers.git]"), "{live}");
    assert_eq!(
        codex_doc()["model"].as_str(),
        Some("gpt-a"),
        "b is not current: {live}"
    );
    let b_row = state.db.get_provider_by_id("b", "codex").unwrap().unwrap();
    assert_eq!(
        b_row.settings_config["credentialRef"], view.settings["credentialRef"],
        "editing a model must retain the same credential binding"
    );
    assert!(b_row
        .settings_config
        .pointer("/auth/OPENAI_API_KEY")
        .is_none());
    assert!(!b_row.settings_config.to_string().contains("sk-b"));
    let b_config = b_row.settings_config["config"].as_str().unwrap();
    assert!(
        b_config.contains("gpt-b2") && !b_config.contains("approval_policy"),
        "{b_config}"
    );

    // 编辑当前的 a：关键字段立刻换进 live。
    let a_row = state.db.get_provider_by_id("a", "codex").unwrap().unwrap();
    let view = ProviderService::editor_view(&state, AppType::Codex, &a_row.settings_config, None)
        .expect("view a");
    let mut edited = view.settings.clone();
    edited["config"] = json!(view.settings["config"]
        .as_str()
        .unwrap()
        .replace("\"gpt-a\"", "\"gpt-a2\""));
    save("a", edited, view.settings.clone()).expect("save a");
    assert_eq!(codex_doc()["model"].as_str(), Some("gpt-a2"));
    assert_eq!(
        codex_doc()["model_providers"]["custom"]["experimental_bearer_token"].as_str(),
        Some("sk-a"),
        "the live writer must resolve the retained credential"
    );
    assert!(codex_text().contains("[mcp_servers.git]"));

    // 打开编辑器之后别的程序改了同一个键：保存时报冲突，什么都不写。
    let a_row = state.db.get_provider_by_id("a", "codex").unwrap().unwrap();
    let view = ProviderService::editor_view(&state, AppType::Codex, &a_row.settings_config, None)
        .expect("view a again");
    let outside = codex_text().replace("\"never\"", "\"untrusted\"");
    fs::write(codex_config_path(), &outside).unwrap();
    let mut edited = view.settings.clone();
    edited["config"] = json!(view.settings["config"]
        .as_str()
        .unwrap()
        .replace("\"never\"", "\"on-failure\""));
    let err = save("a", edited, view.settings.clone()).expect_err("conflict");
    assert!(
        err.to_string()
            .contains(crate::live::patch::EDIT_CONFLICT_CODE),
        "{err}"
    );
    assert_eq!(codex_text(), outside);
}

/// live 里用户自己写的独有字段（`model_verbosity` 这类）不归当前供应商：原样保存不会
/// 把它收进行，切走时也就不会删掉；在编辑器里删掉它就从 live 删；新加的独有字段归
/// 供应商。
#[tokio::test]
#[serial]
async fn codex_editor_leaves_exclusive_fields_from_live_to_the_user() {
    let _home = Home::new();
    set_preservation(true);
    seed_codex(
        &CODEX_USER_LIVE.replace(
            "model = \"gpt-a\"\n",
            "model = \"gpt-a\"\nmodel_verbosity = \"high\"\nmodel_supports_reasoning_summaries = true\n",
        ),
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
    let a_config = |state: &AppState| {
        state
            .db
            .get_provider_by_id("a", "codex")
            .unwrap()
            .unwrap()
            .settings_config["config"]
            .as_str()
            .unwrap()
            .to_string()
    };

    // 只改名、配置原样保存。
    let (mut row, base) = open("a");
    row.name = "renamed".into();
    save(row, base.clone(), base).expect("save as is");
    let config = a_config(&state);
    assert!(
        config.contains("model_context_window = 200000")
            && !config.contains("model_verbosity")
            && !config.contains("model_supports_reasoning_summaries"),
        "{config}"
    );

    // 删掉一个从 live 带进来的，再加一个供应商自己的。
    let (row, base) = open("a");
    let mut edited = base.clone();
    edited["config"] = json!(base["config"]
        .as_str()
        .unwrap()
        .replace("model_supports_reasoning_summaries = true\n", "")
        .replace(
            "model_verbosity",
            "model_auto_compact_token_limit = 100000\nmodel_verbosity"
        ));
    save(row, edited, base).expect("save edits");
    let live = codex_text();
    assert!(
        !live.contains("model_supports_reasoning_summaries")
            && live.contains("model_auto_compact_token_limit = 100000"),
        "{live}"
    );
    let config = a_config(&state);
    assert!(
        config.contains("model_auto_compact_token_limit = 100000")
            && !config.contains("model_verbosity"),
        "{config}"
    );

    ProviderService::switch(&state, AppType::Codex, "b").expect("switch to b");
    let live = codex_doc();
    assert_eq!(live["model_verbosity"].as_str(), Some("high"));
    assert!(live.get("model_auto_compact_token_limit").is_none());
    assert!(live.get("model_context_window").is_none());
}

/// 打开编辑器之后客户端改了一个从 live 带进来的独有字段：用户没动它，保存时不收进行，
/// 也不把打开时的值写回去。live 里生效的 profile 选着路由表时，编辑和新增都照样能存。
#[tokio::test]
#[serial]
async fn codex_editor_leaves_what_the_user_did_not_touch_to_the_client() {
    let _home = Home::new();
    set_preservation(true);
    let live = CODEX_USER_LIVE.replace(
        "model = \"gpt-a\"\n",
        "model = \"gpt-a\"\nmodel_verbosity = \"high\"\n",
    );
    seed_codex(
        &format!("profile = \"work\"\n{live}\n[profiles.work]\nmodel_provider = \"custom\"\n"),
        None,
    );
    let state = state_with(AppType::Codex, &codex_a_b(), "a").await;

    let mut row = state.db.get_provider_by_id("a", "codex").unwrap().unwrap();
    let base = ProviderService::editor_view(&state, AppType::Codex, &row.settings_config, None)
        .expect("view")
        .settings;
    let changed = codex_text().replace("model_verbosity = \"high\"", "model_verbosity = \"low\"");
    fs::write(codex_config_path(), &changed).unwrap();
    row.name = "renamed".into();
    row.settings_config = base.clone();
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
    .expect("save with the profile active");
    let doc = codex_doc();
    assert_eq!(
        doc["model_verbosity"].as_str(),
        Some("low"),
        "{}",
        codex_text()
    );
    assert_eq!(
        doc["profiles"]["work"]["model_provider"].as_str(),
        Some("custom")
    );
    let stored = state.db.get_provider_by_id("a", "codex").unwrap().unwrap();
    assert!(!stored.settings_config["config"]
        .as_str()
        .unwrap()
        .contains("model_verbosity"));

    let draft = codex_row("c", "https://c.example/v1", "");
    let view = ProviderService::editor_view(&state, AppType::Codex, &draft.settings_config, None)
        .expect("draft view");
    add_from_editor(
        &state,
        AppType::Codex,
        draft,
        view.settings.clone(),
        view.settings,
    )
    .expect("add with the profile active");
}

/// 新增对话框打开之后，客户端改了一个从 live 带进来的独有字段：草稿里没有它，保存时不
/// 收进新供应商，切到新供应商再切走，客户端改的值还在。预设自己带的独有字段照样归新
/// 供应商。
#[tokio::test]
#[serial]
async fn codex_add_dialog_leaves_a_live_field_changed_after_opening_to_the_client() {
    let _home = Home::new();
    set_preservation(true);
    seed_codex(
        &CODEX_USER_LIVE.replace(
            "model = \"gpt-a\"\n",
            "model = \"gpt-a\"\nmodel_verbosity = \"high\"\n",
        ),
        None,
    );
    let state = state_with(AppType::Codex, &codex_a_b(), "a").await;
    let config_of = |id: &str| {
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

    let draft = codex_row(
        "c",
        "https://c.example/v1",
        "model_auto_compact_token_limit = 90000",
    );
    let view = ProviderService::editor_view(&state, AppType::Codex, &draft.settings_config, None)
        .expect("draft view");
    let changed = codex_text().replace("model_verbosity = \"high\"", "model_verbosity = \"low\"");
    fs::write(codex_config_path(), changed).unwrap();
    add_from_editor(
        &state,
        AppType::Codex,
        draft,
        view.settings.clone(),
        view.settings,
    )
    .expect("add c");
    let stored = config_of("c");
    assert!(
        stored.contains("model_auto_compact_token_limit = 90000")
            && !stored.contains("model_verbosity"),
        "{stored}"
    );
    ProviderService::switch(&state, AppType::Codex, "c").expect("to c");
    ProviderService::switch(&state, AppType::Codex, "b").expect("to b");
    assert_eq!(codex_doc()["model_verbosity"].as_str(), Some("low"));

    // 旧的调用方不带草稿：退回和 live 里用户自己的值比（live 没被改过时分得清）。
    let mut legacy = codex_row(
        "d",
        "https://d.example/v1",
        "model_auto_compact_token_limit = 80000",
    );
    let base = ProviderService::editor_view(&state, AppType::Codex, &legacy.settings_config, None)
        .expect("legacy view")
        .settings;
    legacy.settings_config = base.clone();
    ProviderService::add_from_editor(
        &state,
        AppType::Codex,
        legacy,
        true,
        Some(crate::services::provider::EditorSave {
            base,
            draft: None,
            on_conflict: Default::default(),
        }),
    )
    .expect("add d");
    let stored = config_of("d");
    assert!(
        stored.contains("model_auto_compact_token_limit = 80000")
            && !stored.contains("model_verbosity"),
        "{stored}"
    );
}

/// 编辑器里把路由表从 custom 改名成别的表：那张表归供应商（按内容收成 custom 表），
/// 不当成全局设置写进 live，切走后表和里面的 Key 都不会留下。
#[tokio::test]
#[serial]
async fn codex_editor_route_table_renamed_in_the_editor_stays_with_the_provider() {
    let _home = Home::new();
    set_preservation(true);
    seed_codex(CODEX_USER_LIVE, None);
    let state = state_with(AppType::Codex, &codex_a_b(), "a").await;

    let mut row = state.db.get_provider_by_id("a", "codex").unwrap().unwrap();
    let view = ProviderService::editor_view(&state, AppType::Codex, &row.settings_config, None)
        .expect("view a");
    let shown = view.settings["config"].as_str().unwrap();
    assert!(shown.contains("[model_providers.custom]\n"), "{shown}");
    let mut edited = view.settings.clone();
    edited["config"] = json!(shown
        .replace(
            "model_provider = \"custom\"",
            "model_provider = \"deepseek\""
        )
        .replace(
            "[model_providers.custom]\n",
            "[model_providers.deepseek]\nexperimental_bearer_token = \"sk-secret\"\n",
        ));
    row.settings_config = edited;
    ProviderService::update_from_editor(
        &state,
        AppType::Codex,
        None,
        row,
        Some(crate::services::provider::EditorSave {
            base: view.settings,
            draft: None,
            on_conflict: Default::default(),
        }),
    )
    .expect("save");
    let live = codex_text();
    assert!(!live.contains("[model_providers.deepseek]"), "{live}");
    assert!(live.contains("[model_providers.ollama_local]"), "{live}");

    ProviderService::switch(&state, AppType::Codex, "b").expect("switch to b");
    let live = codex_text();
    assert!(
        !live.contains("sk-secret") && !live.contains("deepseek"),
        "{live}"
    );
}

#[tokio::test]
#[serial]
async fn codex_add_dialog_saves_key_fields_to_the_row_and_global_edits_to_live() {
    let _home = Home::new();
    set_preservation(true);
    seed_codex(CODEX_USER_LIVE, None);
    let state = state_with(AppType::Codex, &codex_a_b(), "a").await;

    // 新增 c：显示的是切到 c 之后的 config.toml，全局部分来自 live。
    let draft = codex_row("c", "https://c.example/v1", "");
    let view = ProviderService::editor_view(&state, AppType::Codex, &draft.settings_config, None)
        .expect("view c");
    let shown = view.settings["config"].as_str().unwrap().to_string();
    assert!(
        shown.contains("gpt-c") && shown.contains("approval_policy"),
        "{shown}"
    );
    let mut edited = view.settings.clone();
    edited["config"] = json!(shown.replace("\"on-request\"", "\"never\""));
    add_from_editor(&state, AppType::Codex, draft, edited, view.settings).expect("add c");

    let live = codex_text();
    assert!(live.contains("approval_policy = \"never\""), "{live}");
    assert_eq!(codex_doc()["model"].as_str(), Some("gpt-a"), "{live}");
    let c = state.db.get_provider_by_id("c", "codex").unwrap().unwrap();
    let c_config = c.settings_config["config"].as_str().unwrap();
    assert!(
        c_config.contains("gpt-c") && !c_config.contains("approval_policy"),
        "{c_config}"
    );
    assert_eq!(
        c.meta.as_ref().and_then(|meta| meta.common_config_enabled),
        Some(true)
    );
}

/// 新增对话框的底已经套了预设：预设带的独有字段归新供应商，live 里用户自己写的不归它。
#[tokio::test]
#[serial]
async fn codex_add_dialog_keeps_the_users_exclusive_fields_out_of_the_new_row() {
    let _home = Home::new();
    set_preservation(true);
    seed_codex(
        &CODEX_USER_LIVE.replace(
            "model = \"gpt-a\"\n",
            "model = \"gpt-a\"\nmodel_verbosity = \"high\"\n",
        ),
        None,
    );
    let state = state_with(AppType::Codex, &codex_a_b(), "a").await;

    let draft = codex_row(
        "c",
        "https://c.example/v1",
        "model_auto_compact_token_limit = 90000\n",
    );
    let view = ProviderService::editor_view(&state, AppType::Codex, &draft.settings_config, None)
        .expect("view c");
    let shown = view.settings["config"].as_str().unwrap();
    assert!(
        shown.contains("model_verbosity") && shown.contains("model_auto_compact_token_limit"),
        "{shown}"
    );
    add_from_editor(
        &state,
        AppType::Codex,
        draft,
        view.settings.clone(),
        view.settings,
    )
    .expect("add c");

    let c = state.db.get_provider_by_id("c", "codex").unwrap().unwrap();
    let c_config = c.settings_config["config"].as_str().unwrap();
    assert!(
        c_config.contains("model_auto_compact_token_limit = 90000")
            && !c_config.contains("model_verbosity"),
        "{c_config}"
    );
}

/// `src/config/codexTemplates.ts` 的 `getCodexCustomTemplate()`：Key 为空、
/// `requires_openai_auth = true`。新增对话框一打开就投影它。
fn codex_keyless_template() -> Value {
    json!({
        "auth": { "OPENAI_API_KEY": "" },
        "config": "model_provider = \"custom\"\nmodel = \"gpt-5.6-sol\"\n\n[model_providers.custom]\nname = \"custom\"\nwire_api = \"responses\"\nrequires_openai_auth = true\n",
    })
}

/// 没填 Key 的草稿：显示「切过去之后的样子」和只存行都不拿切换的安全闸拒绝，要进 live
/// 时（路由到它、直连切到它）照样拒绝，否则会把 ChatGPT 登录发给第三方。
#[tokio::test]
#[serial]
async fn codex_keyless_draft_is_shown_and_saved_but_never_written_to_live() {
    let _home = Home::new();
    set_preservation(true);
    seed_codex("model = \"gpt-5.4\"\n", Some(&chatgpt_login("acct")));
    let [a, b] = codex_a_b();
    let official = codex_official();
    let state = state_with(AppType::Codex, &[a, b, official.clone()], &official.id).await;
    ProviderService::switch(&state, AppType::Codex, &official.id).expect("official");
    let template = codex_keyless_template();
    let view = |state: &AppState, label: &str| -> Value {
        let view = ProviderService::editor_view(state, AppType::Codex, &template, None)
            .unwrap_or_else(|err| panic!("{label}: cannot show the template: {err}"));
        let shown = view.settings["config"].as_str().unwrap().to_string();
        assert!(!shown.contains("pending-key"), "{label}: {shown}");
        let doc: toml::Table = toml::from_str(&shown).unwrap();
        assert_eq!(
            doc["model_provider"].as_str(),
            Some("custom"),
            "{label}: {shown}"
        );
        assert!(doc.get("openai_base_url").is_none(), "{label}: {shown}");
        let route = &doc["model_providers"]["custom"];
        assert_eq!(
            route["requires_openai_auth"].as_bool(),
            Some(true),
            "{label}: {shown}"
        );
        assert!(
            route.get("experimental_bearer_token").is_none(),
            "{label}: {shown}"
        );
        view.settings
    };

    // 直连（当前是官方卡）。
    view(&state, "direct");
    // 代理的官方路由：live 顶层是 openai_base_url。
    enter(&state, &AppType::Codex, false).await.expect("enter");
    let routed = codex_text();
    assert!(routed.contains("openai_base_url"), "{routed}");
    let shown = view(&state, "official proxy route");

    // 表单确认过「不填 Key 也保存」：只存行，live 不动，占位 Key 不进行。
    let draft = Provider::with_id("c".into(), "C".into(), template.clone(), None);
    add_from_editor(&state, AppType::Codex, draft, shown.clone(), shown)
        .expect("a keyless row can be saved");
    assert_eq!(codex_text(), routed);
    let c = state.db.get_provider_by_id("c", "codex").unwrap().unwrap();
    let c_config = c.settings_config["config"].as_str().unwrap();
    assert!(!c_config.contains("pending-key"), "{c_config}");
    assert!(
        !c_config.contains("experimental_bearer_token"),
        "{c_config}"
    );
    assert!(
        c_config.contains("requires_openai_auth = true"),
        "{c_config}"
    );

    // 路由到它、直连切到它都拒绝，live 不动。
    let err = ProviderService::switch(&state, AppType::Codex, "c").expect_err("route to c");
    assert!(err.to_string().contains("requires_openai_auth"), "{err}");
    assert_eq!(codex_text(), routed);
    exit(&state, &AppType::Codex).await.expect("exit");
    let direct_live = codex_text();
    let err = ProviderService::switch(&state, AppType::Codex, "c").expect_err("switch to c");
    assert!(err.to_string().contains("requires_openai_auth"), "{err}");
    assert_eq!(codex_text(), direct_live);
    assert_eq!(
        direct(&state, &AppType::Codex).as_deref(),
        Some(official.id.as_str())
    );
}

/// 直连模式下编辑当前供应商：保存会把关键字段一起换进 live，这时去掉 Key 照样拒绝，行
/// 撤回、live 不动。
#[tokio::test]
#[serial]
async fn codex_editing_the_current_provider_into_a_keyless_row_is_refused() {
    let _home = Home::new();
    set_preservation(true);
    seed_codex(CODEX_USER_LIVE, Some(&chatgpt_login("acct")));
    let state = state_with(AppType::Codex, &codex_a_b(), "a").await;
    ProviderService::switch(&state, AppType::Codex, "a").expect("a");
    let before_live = codex_text();
    let mut row = state.db.get_provider_by_id("a", "codex").unwrap().unwrap();
    let before_row = row.settings_config.clone();

    let base = ProviderService::editor_view(&state, AppType::Codex, &row.settings_config, None)
        .expect("view")
        .settings;
    let mut doc: toml_edit::DocumentMut = base["config"].as_str().unwrap().parse().unwrap();
    doc["model_providers"]["custom"]["requires_openai_auth"] = toml_edit::value(true);
    let mut edited = base.clone();
    edited["config"] = json!(doc.to_string());
    edited["auth"]["OPENAI_API_KEY"] = json!("");
    row.settings_config = edited;
    let err = ProviderService::update_from_editor(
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
    .expect_err("the current provider cannot lose its key");
    assert_eq!(
        err.to_string(),
        "provider_secret_invalid",
        "retaining a key cannot change its auth role"
    );
    assert_eq!(codex_text(), before_live);
    assert_eq!(
        state
            .db
            .get_provider_by_id("a", "codex")
            .unwrap()
            .unwrap()
            .settings_config,
        before_row
    );
}

/// 新增第一个供应商会同时写进 live：没填 Key 照样拒绝，行不留。
#[tokio::test]
#[serial]
async fn codex_adding_a_keyless_first_provider_is_refused() {
    let _home = Home::new();
    set_preservation(true);
    seed_codex("model = \"gpt-5.4\"\n", Some(&chatgpt_login("acct")));
    let state = state_without_providers().await;
    let before = codex_text();
    let template = codex_keyless_template();
    let base = ProviderService::editor_view(&state, AppType::Codex, &template, None)
        .expect("view")
        .settings;
    let draft = Provider::with_id("c".into(), "C".into(), template, None);
    let err = add_from_editor(&state, AppType::Codex, draft, base.clone(), base)
        .expect_err("a keyless first provider would go live");
    assert!(err.to_string().contains("requires_openai_auth"), "{err}");
    assert!(state.db.get_provider_by_id("c", "codex").unwrap().is_none());
    assert_eq!(codex_text(), before);
}
