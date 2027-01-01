#![cfg(test)]
use super::super::projection::{CLAUDE_MAX_CONTEXT_ENV, CLAUDE_MODEL_PICKER};
use super::*;

// ---- Stack 模型（`mode::stack`） ----

fn stack_rows() -> [Provider; 3] {
    [
        claude("a", "https://a.example", json!({})),
        claude(
            "kimi",
            "https://kimi.example",
            json!({
                "ANTHROPIC_MODEL": "kimi-k3",
                "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "128000"
            }),
        ),
        claude(
            "zhipu",
            "https://zhipu.example",
            json!({ "ANTHROPIC_MODEL": "glm-5.2[1M]" }),
        ),
    ]
}

fn stack_state() -> StackState {
    state::stack(&DeviceStore::for_device(), "claude").unwrap()
}

/// 用户自己可能打开的模型发现开关（聚合模式不再写它）。
const DISCOVERY_ENV: &str = "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY";

/// `/model` 里列的 Stack 模型 id；没有 `modelPicker` 时为 `None`。
fn picker() -> Option<Vec<String>> {
    let picker = settings().get(CLAUDE_MODEL_PICKER)?.clone();
    assert_eq!(picker["replaceBuiltInOptions"], true, "{picker}");
    Some(
        picker["options"]
            .as_array()
            .expect("options")
            .iter()
            .map(|row| row["model"].as_str().expect("model").to_string())
            .collect(),
    )
}

async fn set_member(state: &AppState, id: &str, enabled: bool) -> Vec<StackMemberView> {
    set_stack_member(state, &AppType::Claude, id, enabled)
        .await
        .unwrap_or_else(|error| panic!("set {id}={enabled}: {error:?}"));
    stack_views(state, &AppType::Claude).unwrap().members
}

#[tokio::test]
#[serial]
async fn fyagent_startup_preserves_stack_members_default_and_client_catalog() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(AppType::Claude, &stack_rows(), "a").await;
    enter_with_route(&state, &AppType::Claude, true, Some("kimi"))
        .await
        .expect("enter aggregation");
    set_member(&state, "zhipu", true).await;
    let expected_picker = picker();
    let expected_live = settings();

    // FyAgent's legacy crash recovery must leave the upstream mode owner in charge.
    state.proxy_service.recover_from_crash().await.unwrap();
    assert_eq!(settings(), expected_live);
    state.proxy_service.stop().await.unwrap();
    // The new mode is authoritative even when the old enabled mirror is stale.
    state
        .db
        .set_proxy_flags_sync("claude", false, false)
        .unwrap();
    crate::restore_proxy_state_on_startup(&state).await;
    assert_eq!(picker(), expected_picker);
    assert_eq!(in_use(&state, &AppType::Claude).as_deref(), Some("kimi"));
    assert!(stack_state().enabled);

    detach_all(&state).await;
    assert!(!mode(&AppType::Claude).attached);
    assert!(mode(&AppType::Claude).is_proxy());
    assert_back_to_user_settings();
    crate::restore_proxy_state_on_startup(&state).await;
    assert!(mode(&AppType::Claude).attached);
    assert_eq!(picker(), expected_picker);
    assert_eq!(in_use(&state, &AppType::Claude).as_deref(), Some("kimi"));
    exit(&state, &AppType::Claude).await.unwrap();
}

#[tokio::test]
#[serial]
async fn stack_models_join_the_claude_contract_and_leave_with_it() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(AppType::Claude, &stack_rows(), "a").await;
    enter(&state, &AppType::Claude, true).await.expect("enter");
    let only_default_bytes = fs::read(settings_path()).unwrap();
    let only_default_contract = mode(&AppType::Claude).contract.unwrap();

    // 进入 Stack 模式时默认那家（a）已经在名单里，照常发布；四档都指向它的第一个模型。
    assert_eq!(stack_state().members, vec!["a"]);
    assert_eq!(
        picker(),
        Some(vec!["ccs-claude-a--claude-sonnet-4-6".to_string()])
    );
    let options = &settings()[CLAUDE_MODEL_PICKER]["options"][0];
    assert_eq!(options["label"], "claude-sonnet-4-6（A）");
    assert_eq!(options["description"], "claude-sonnet-4-6 · 200K");
    let env = settings()["env"].clone();
    assert!(env.get(DISCOVERY_ENV).is_none(), "{env}");
    for role in ["HAIKU", "SONNET", "OPUS", "FABLE"] {
        assert_eq!(
            env[format!("ANTHROPIC_DEFAULT_{role}_MODEL")],
            "ccs-claude-a--claude-sonnet-4-6",
            "{role}"
        );
        assert_eq!(
            env[format!("ANTHROPIC_DEFAULT_{role}_MODEL_NAME")],
            "claude-sonnet-4-6",
            "{role}"
        );
    }
    let views = set_member(&state, "kimi", true).await;
    assert_eq!(views.len(), 2);
    assert!(views[0].route);
    assert_eq!(views[0].model_ids, vec!["ccs-claude-a--claude-sonnet-4-6"]);
    assert_eq!(stack_state().key_of("kimi"), Some("kimi"));
    assert_eq!(views[1].model_ids, vec!["ccs-claude-kimi--kimi-k3"]);
    assert_eq!(
        picker(),
        Some(vec![
            "ccs-claude-a--claude-sonnet-4-6".to_string(),
            "ccs-claude-kimi--kimi-k3".to_string(),
        ])
    );
    let env = settings()["env"].clone();
    assert_eq!(env[CLAUDE_MAX_CONTEXT_ENV], "128000");
    assert_eq!(
        env["ANTHROPIC_DEFAULT_SONNET_MODEL"],
        "ccs-claude-a--claude-sonnet-4-6"
    );
    assert_eq!(
        mode(&AppType::Claude).contract.unwrap().exclusive[CLAUDE_MAX_CONTEXT_ENV],
        "128000"
    );

    // 1M 的 Stack 模型不影响 MAX。
    set_member(&state, "zhipu", true).await;
    assert_eq!(settings()["env"][CLAUDE_MAX_CONTEXT_ENV], "128000");
    set_member(&state, "kimi", false).await;
    assert_eq!(
        picker(),
        Some(vec![
            "ccs-claude-a--claude-sonnet-4-6".to_string(),
            "ccs-claude-zhipu--glm-5.2[1M]".to_string(),
        ])
    );
    let env = settings()["env"].clone();
    assert!(env.get(CLAUDE_MAX_CONTEXT_ENV).is_none(), "{env}");

    // 只剩默认那家：客户端文件和契约回到刚进入时的样子，登记簿保留。
    set_member(&state, "zhipu", false).await;
    assert_eq!(fs::read(settings_path()).unwrap(), only_default_bytes);
    assert_eq!(
        mode(&AppType::Claude).contract.unwrap(),
        only_default_contract
    );
    let stack = stack_state();
    assert_eq!(stack.members, vec!["a"]);
    assert_eq!(stack.key_of("kimi"), Some("kimi"));
    assert_eq!(stack.key_of("zhipu"), Some("zhipu"));

    exit(&state, &AppType::Claude).await.expect("exit");
    assert_back_to_user_settings();
}

#[tokio::test]
#[serial]
async fn a_users_own_model_discovery_switch_survives_switches_and_proxy_mode() {
    let _home = Home::new();
    let mut user: Value = serde_json::from_str(USER_SETTINGS).unwrap();
    user["env"][DISCOVERY_ENV] = json!("1");
    seed_settings(&serde_json::to_string_pretty(&user).unwrap());
    let state = state_with(AppType::Claude, &stack_rows(), "a").await;
    let discovery = || settings()["env"].get(DISCOVERY_ENV).cloned();

    ProviderService::switch(&state, AppType::Claude, "kimi").expect("direct kimi");
    assert_eq!(discovery(), Some(json!("1")));
    enter(&state, &AppType::Claude, false).await.expect("enter");
    exit(&state, &AppType::Claude).await.expect("exit");
    assert_eq!(discovery(), Some(json!("1")), "no stacked models");
}

/// `modelPicker` 是关键字段：聚合模式下换成 Stack 模型列表，用户自己配的不保留；离开
/// 聚合模式（退出代理、直连切换）都清掉。
#[tokio::test]
#[serial]
async fn the_stack_model_picker_replaces_a_users_own_and_leaves_with_stack_mode() {
    let _home = Home::new();
    let mut user: Value = serde_json::from_str(USER_SETTINGS).unwrap();
    user[CLAUDE_MODEL_PICKER] = json!({ "options": [{ "model": "mine" }] });
    seed_settings(&serde_json::to_string_pretty(&user).unwrap());
    let state = state_with(AppType::Claude, &stack_rows(), "a").await;

    enter(&state, &AppType::Claude, true).await.expect("enter");
    assert_eq!(
        picker(),
        Some(vec!["ccs-claude-a--claude-sonnet-4-6".to_string()])
    );

    exit(&state, &AppType::Claude).await.expect("exit");
    assert!(settings().get(CLAUDE_MODEL_PICKER).is_none());
    assert_back_to_user_settings();
}

#[tokio::test]
#[serial]
async fn stack_models_leave_the_client_file_on_exit_and_come_back_on_enter() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(AppType::Claude, &stack_rows(), "a").await;

    // 不在代理模式：只存名单，客户端文件不动。
    set_member(&state, "kimi", true).await;
    assert_eq!(fs::read_to_string(settings_path()).unwrap(), USER_SETTINGS);
    assert!(stack_state().is_member("kimi"));

    enter(&state, &AppType::Claude, true).await.expect("enter");
    assert!(picker().is_some());
    assert_eq!(settings()["env"][CLAUDE_MAX_CONTEXT_ENV], "128000");

    exit(&state, &AppType::Claude).await.expect("exit");
    assert_back_to_user_settings();
    assert!(
        stack_state().is_member("kimi"),
        "the list outlives proxy mode"
    );
}

#[tokio::test]
#[serial]
async fn the_default_leads_the_aliases_and_repeating_a_target_changes_nothing() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(AppType::Claude, &stack_rows(), "a").await;
    enter(&state, &AppType::Claude, true).await.expect("enter");
    let before = fs::read(settings_path()).unwrap();

    // 路由那家已经在名单里：再加一次什么都不变。
    let views = set_member(&state, "a", true).await;
    assert_eq!(views.len(), 1);
    assert_eq!(fs::read(settings_path()).unwrap(), before);

    set_member(&state, "kimi", true).await;
    let with_kimi = fs::read(settings_path()).unwrap();
    set_member(&state, "kimi", true).await;
    assert_eq!(fs::read(settings_path()).unwrap(), with_kimi);
    assert_eq!(stack_state().members, vec!["a", "kimi"]);

    // 换默认到名单里的 kimi：四档跟着指向 kimi 的第一个模型，两家都照常发布。
    ProviderService::switch(&state, AppType::Claude, "kimi").expect("switch route");
    assert!(picker().is_some());
    let env = settings()["env"].clone();
    assert_eq!(env[CLAUDE_MAX_CONTEXT_ENV], "128000");
    assert_eq!(
        env["ANTHROPIC_DEFAULT_OPUS_MODEL"],
        "ccs-claude-kimi--kimi-k3"
    );
    assert_eq!(env["ANTHROPIC_DEFAULT_OPUS_MODEL_NAME"], "kimi-k3");
    let views = stack_views(&state, &AppType::Claude).unwrap().members;
    let published: Vec<(&str, bool, usize)> = views
        .iter()
        .map(|view| (view.provider_id.as_str(), view.route, view.model_ids.len()))
        .collect();
    assert_eq!(published, vec![("a", false, 1), ("kimi", true, 1)]);
}

#[tokio::test]
#[serial]
async fn routing_mode_and_stack_mode_share_the_list() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(AppType::Claude, &stack_rows(), "a").await;
    set_member(&state, "kimi", true).await;

    // 路由模式：名单在也不发布。
    enter(&state, &AppType::Claude, false)
        .await
        .expect("routing");
    assert_eq!(picker(), None);
    assert!(!stack_views(&state, &AppType::Claude).unwrap().active);

    // 已经在代理模式时换成 Stack 模式：默认那家加入名单，其余的发布。
    enter(&state, &AppType::Claude, true)
        .await
        .expect("stack mode");
    assert!(picker().is_some());
    assert!(stack_views(&state, &AppType::Claude).unwrap().active);
    assert_eq!(stack_state().members, vec!["kimi", "a"]);

    // 换回路由模式：名单留着，客户端里的 Stack 模型去掉。
    enter(&state, &AppType::Claude, false)
        .await
        .expect("routing again");
    assert_eq!(picker(), None);
    assert_eq!(stack_state().members, vec!["kimi", "a"]);
    assert!(!stack_state().enabled);

    // 退出再以 Stack 模式进入：名单原样恢复。
    exit(&state, &AppType::Claude).await.expect("exit");
    assert_back_to_user_settings();
    enter(&state, &AppType::Claude, true)
        .await
        .expect("stack mode again");
    assert!(picker().is_some());
    assert_eq!(stack_state().members, vec!["kimi", "a"]);
}

#[tokio::test]
#[serial]
async fn entering_with_a_picked_route_changes_target_and_mode_in_one_step() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(AppType::Claude, &stack_rows(), "a").await;
    let view = || app_mode_view(&state, &AppType::Claude).expect("mode view");

    assert_eq!(view().mode, "direct");
    assert_eq!(view().direct_provider_id.as_deref(), Some("a"));

    // 直连 → 路由，路由到确认框里选的那家；直连指针不动。
    enter_with_route(&state, &AppType::Claude, false, Some("kimi"))
        .await
        .expect("route to kimi");
    assert_eq!(view().mode, "route");
    assert_eq!(view().route_provider_id.as_deref(), Some("kimi"));
    assert_eq!(view().direct_provider_id.as_deref(), Some("a"));

    // 路由 → Stack，默认换成另一家：同一把锁里一次写完，不经过直连。
    enter_with_route(&state, &AppType::Claude, true, Some("zhipu"))
        .await
        .expect("stack with zhipu");
    assert_eq!(view().mode, "stack");
    assert_eq!(view().route_provider_id.as_deref(), Some("zhipu"));
    assert!(stack_state().members.contains(&"zhipu".to_string()));

    // 回到直连：路由目标留着，下次进入沿用。
    exit(&state, &AppType::Claude).await.expect("exit");
    assert_eq!(view().mode, "direct");
    assert_eq!(view().route_provider_id.as_deref(), Some("zhipu"));
    assert_back_to_user_settings();

    // 选了不存在的供应商：什么都不改。
    enter_with_route(&state, &AppType::Claude, false, Some("missing"))
        .await
        .expect_err("unknown provider");
    assert_eq!(view().mode, "direct");
}

#[tokio::test]
#[serial]
async fn setting_the_route_in_direct_mode_only_records_it() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let mut official = claude("official", "https://api.anthropic.com", json!({}));
    official.category = Some("official".to_string());
    let [a, kimi, zhipu] = stack_rows();
    let state = state_with(AppType::Claude, &[a, kimi, zhipu, official], "a").await;
    let view = || app_mode_view(&state, &AppType::Claude).expect("mode view");

    // 直连模式：只记下指针。模式、直连指针、名单、客户端文件都不动。
    set_route(&state, &AppType::Claude, "kimi")
        .await
        .expect("remember kimi");
    assert_eq!(view().mode, "direct");
    assert_eq!(view().route_provider_id.as_deref(), Some("kimi"));
    assert_eq!(view().direct_provider_id.as_deref(), Some("a"));
    assert_eq!(in_use(&state, &AppType::Claude).as_deref(), Some("a"));
    assert!(stack_state().is_empty());
    assert_back_to_user_settings();

    // 不存在的、不能走代理的官方订阅：拒绝，记下的那家不变。
    set_route(&state, &AppType::Claude, "missing")
        .await
        .expect_err("unknown provider");
    set_route(&state, &AppType::Claude, "official")
        .await
        .expect_err("official subscription");
    assert_eq!(view().route_provider_id.as_deref(), Some("kimi"));

    // 进入聚合模式沿用记下的那家：它是默认，随之加入名单。
    enter(&state, &AppType::Claude, true).await.expect("enter");
    assert_eq!(view().mode, "stack");
    assert_eq!(view().route_provider_id.as_deref(), Some("kimi"));
    assert_eq!(stack_state().members, vec!["kimi"]);

    // 已经在聚合模式：当场换默认，新默认也加入名单。
    set_route(&state, &AppType::Claude, "zhipu")
        .await
        .expect("set default");
    assert_eq!(in_use(&state, &AppType::Claude).as_deref(), Some("zhipu"));
    assert_eq!(stack_state().members, vec!["kimi", "zhipu"]);
    exit(&state, &AppType::Claude).await.expect("exit");
    assert_back_to_user_settings();
}

#[tokio::test]
#[serial]
async fn the_default_cannot_be_removed_and_a_new_default_joins_the_list() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(AppType::Claude, &stack_rows(), "a").await;
    enter(&state, &AppType::Claude, true).await.expect("enter");

    let error = set_stack_member(&state, &AppType::Claude, "a", false)
        .await
        .expect_err("the default");
    assert!(!error.partial);
    assert_eq!(stack_state().members, vec!["a"]);

    // 设为默认（比如托盘里点）一家还没添加的：一起加入名单，原来的默认留在名单里，
    // 之后可以移除。四档指向新默认的第一个模型：1M 模型三档带标记，haiku 不带。
    ProviderService::switch(&state, AppType::Claude, "zhipu").expect("set default");
    assert_eq!(stack_state().members, vec!["a", "zhipu"]);
    assert!(picker().is_some());
    let env = settings()["env"].clone();
    assert_eq!(
        env["ANTHROPIC_DEFAULT_SONNET_MODEL"],
        "ccs-claude-zhipu--glm-5.2[1M]"
    );
    assert_eq!(
        env["ANTHROPIC_DEFAULT_HAIKU_MODEL"],
        "ccs-claude-zhipu--glm-5.2"
    );
    let with_a = settings();
    set_member(&state, "a", false).await;
    assert_eq!(stack_state().members, vec!["zhipu"]);
    assert_eq!(
        picker(),
        Some(vec!["ccs-claude-zhipu--glm-5.2[1M]".to_string()])
    );
    let env = settings()["env"].clone();
    assert_eq!(env, with_a["env"], "a is not the default any more");
}

#[tokio::test]
#[serial]
async fn changing_the_main_page_switch_sends_apps_in_the_other_mode_back_to_direct() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(AppType::Claude, &stack_rows(), "a").await;
    set_member(&state, "kimi", true).await;
    enter(&state, &AppType::Claude, true).await.expect("enter");

    // 换成显示路由开关之前，Stack 模式的应用退回直连；路由模式的不动。
    assert!(exit_apps_in_mode(&state, false).await.unwrap().is_empty());
    assert!(current::is_proxy(&AppType::Claude));
    assert_eq!(
        exit_apps_in_mode(&state, true).await.unwrap(),
        vec!["claude"]
    );
    assert!(!current::is_proxy(&AppType::Claude));
    assert_back_to_user_settings();
    assert_eq!(stack_state().members, vec!["kimi", "a"], "the list stays");
}

#[tokio::test]
#[serial]
async fn claude_desktop_model_mapping_keeps_the_server_running() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(
        AppType::Claude,
        &[claude("a", "https://a.example", json!({}))],
        "a",
    )
    .await;
    let mut mapping = Provider::with_id(
        "map".to_string(),
        "Map".to_string(),
        json!({ "env": { "ANTHROPIC_BASE_URL": "https://map.example" } }),
        None,
    );
    mapping.meta = Some(crate::provider::ProviderMeta {
        claude_desktop_mode: Some(crate::provider::ClaudeDesktopMode::Proxy),
        ..Default::default()
    });
    let desktop = AppType::ClaudeDesktop;
    state
        .db
        .save_provider(desktop.as_str(), &mapping)
        .expect("save mapping provider");
    crate::settings::set_current_provider(&desktop, Some("map")).expect("desktop current");

    // Claude Code 退出路由时，Desktop 还在用模型映射，服务不能跟着停。
    enter(&state, &AppType::Claude, false).await.expect("enter");
    exit(&state, &AppType::Claude).await.expect("exit");
    assert!(state.proxy_service.is_running().await);

    // 服务被手动停掉后，下一次检查（启动、切换、应用项目）会把它拉起来。
    state.proxy_service.stop().await.expect("stop");
    crate::restore_proxy_state_on_startup(&state).await;
    assert!(state.proxy_service.is_running().await);

    // 从映射卡换走时 Claude Code 还在路由：服务留着，等它退出路由时再停。
    enter(&state, &AppType::Claude, false).await.expect("enter");
    crate::settings::set_current_provider(&desktop, None).expect("clear desktop current");
    state
        .db
        .delete_provider(desktop.as_str(), "map")
        .expect("drop mapping");
    sync_desktop_mapping_service(&state, true).await;
    assert!(state.proxy_service.is_running().await);
    exit(&state, &AppType::Claude).await.expect("exit");
    assert!(!state.proxy_service.is_running().await);

    // 换卡前就不是映射卡：用户在设置页手动开的服务不碰。
    state.proxy_service.start().await.expect("manual start");
    sync_desktop_mapping_service(&state, false).await;
    assert!(state.proxy_service.is_running().await);

    // 从映射卡换走、没人在用：顺手停掉。
    sync_desktop_mapping_service(&state, true).await;
    assert!(!state.proxy_service.is_running().await);
}

#[tokio::test]
#[serial]
async fn changing_the_main_page_switch_with_nothing_to_exit_keeps_the_server() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(AppType::Claude, &stack_rows(), "a").await;
    // 各应用都直连，服务是用户手动开的（或者 Claude Desktop 的模型映射在用）。
    state.proxy_service.start().await.expect("start");

    assert!(exit_apps_in_mode(&state, true).await.unwrap().is_empty());
    assert!(state.proxy_service.is_running().await);
    state.proxy_service.stop().await.expect("stop");
}

#[tokio::test]
#[serial]
async fn a_failover_finishing_after_entering_stack_mode_is_dropped() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(AppType::Claude, &stack_rows(), "a").await;
    enter(&state, &AppType::Claude, true).await.expect("enter");
    let before = fs::read(settings_path()).unwrap();

    // 进入 Stack 模式之前发出的路由请求，这时才转移到 kimi 成功。
    assert!(!record_failover_route(&state, &AppType::Claude, "kimi")
        .await
        .expect("record failover"));
    assert_eq!(in_use(&state, &AppType::Claude).as_deref(), Some("a"));
    assert_eq!(stack_state().members, vec!["a"]);
    assert_eq!(fs::read(settings_path()).unwrap(), before);
}

#[tokio::test]
#[serial]
async fn enabling_failover_cannot_move_the_default_in_stack_mode() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(AppType::Claude, &stack_rows(), "a").await;
    enter(&state, &AppType::Claude, false)
        .await
        .expect("routing");
    set_member(&state, "kimi", true).await;

    // 进入 Stack 模式做到一半失败：锁外读到的还是路由模式，拿切换锁补完之后才是 Stack 模式。
    failpoint::crash_at(Some("published:0"));
    enter(&state, &AppType::Claude, true)
        .await
        .expect_err("crash");
    failpoint::crash_at(None);
    assert!(!crate::mode::stack::stack_mode_now(&AppType::Claude));

    switch_route_for_failover(&state, &AppType::Claude, "kimi")
        .await
        .expect_err("stack mode");
    assert!(crate::mode::stack::stack_mode_now(&AppType::Claude));
    assert_eq!(in_use(&state, &AppType::Claude).as_deref(), Some("a"));

    // 路由模式照常切到 P1。
    enter(&state, &AppType::Claude, false)
        .await
        .expect("routing");
    switch_route_for_failover(&state, &AppType::Claude, "kimi")
        .await
        .expect("switch");
    assert_eq!(in_use(&state, &AppType::Claude).as_deref(), Some("kimi"));
    state.proxy_service.stop().await.unwrap();
}

#[tokio::test]
#[serial]
async fn stack_mode_sends_default_requests_to_the_default_only() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(AppType::Claude, &stack_rows(), "a").await;
    // 故障转移开着，队列里还有别家。
    let mut config = state.db.get_proxy_config_for_app("claude").await.unwrap();
    config.auto_failover_enabled = true;
    state.db.update_proxy_config_for_app(config).await.unwrap();
    for id in ["a", "kimi"] {
        state.db.add_to_failover_queue("claude", id).unwrap();
    }
    let proxy = crate::proxy::server::ProxyState::for_test(state.db.clone());
    let body = json!({ "model": "claude-sonnet-5", "messages": [] });
    let headers = axum::http::HeaderMap::new();
    let context = || {
        crate::proxy::handler_context::RequestContext::new(
            &proxy,
            &body,
            &headers,
            AppType::Claude,
            "Claude",
            "claude",
            None,
        )
    };
    let chain = |ctx: &crate::proxy::handler_context::RequestContext| {
        ctx.get_providers()
            .into_iter()
            .map(|provider| provider.id)
            .collect::<Vec<_>>()
    };

    enter(&state, &AppType::Claude, false)
        .await
        .expect("routing");
    let ctx = context().await.expect("routing context");
    // A legacy queue is not permission to bill a second provider.
    assert_eq!(chain(&ctx), vec!["a"]);
    assert!(ctx.app_config.auto_failover_enabled);

    enter(&state, &AppType::Claude, true)
        .await
        .expect("stack mode");
    let ctx = context().await.expect("stack mode context");
    assert_eq!(chain(&ctx), vec!["a"]);
    assert!(!ctx.app_config.auto_failover_enabled);
    let queued = || {
        state
            .db
            .get_failover_queue("claude")
            .unwrap()
            .into_iter()
            .map(|item| item.provider_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(queued(), ["a", "kimi"]);
    enter(&state, &AppType::Claude, false)
        .await
        .expect("return to routing");
    let ctx = context().await.expect("restored routing context");
    assert_eq!(chain(&ctx), vec!["a"]);
    assert!(ctx.app_config.auto_failover_enabled);
    assert_eq!(queued(), ["a", "kimi"]);
}

#[tokio::test]
#[serial]
async fn official_accounts_cannot_be_stacked() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let mut official = claude("official", "https://api.anthropic.com", json!({}));
    official.category = Some("official".to_string());
    let rows = [claude("a", "https://a.example", json!({})), official];
    let state = state_with(AppType::Claude, &rows, "a").await;
    let error = set_stack_member(&state, &AppType::Claude, "official", true)
        .await
        .expect_err("official");
    assert!(!error.partial);
    assert!(stack_state().is_empty());
    let error = set_stack_member(&state, &AppType::Claude, "missing", true)
        .await
        .expect_err("missing");
    assert!(!error.partial);
}

#[tokio::test]
#[serial]
async fn a_failed_stack_change_says_whether_it_will_be_finished() {
    for (point, partial) in [
        ("pending", false),
        ("marked", true),
        ("published:0", true),
        ("target", true),
    ] {
        let _home = Home::new();
        seed_settings(USER_SETTINGS);
        let state = state_with(AppType::Claude, &stack_rows(), "a").await;
        enter(&state, &AppType::Claude, true).await.expect("enter");

        failpoint::crash_at(Some(point));
        let error = set_stack_member(&state, &AppType::Claude, "kimi", true)
            .await
            .expect_err(point);
        failpoint::crash_at(None);
        assert_eq!(error.partial, partial, "{point}: {error:?}");
        // 状态落定之前失败，已落定的名单还是旧的。
        assert_eq!(
            stack_state().is_member("kimi"),
            point == "target",
            "{point}"
        );

        // 再发一次同样的目标值：先补完（或丢弃）上一次，再应用，结果都是新名单。
        set_member(&state, "kimi", true).await;
        assert!(stack_state().is_member("kimi"), "{point}");
        assert!(picker().is_some(), "{point}");
        assert!(state::pending(&DeviceStore::for_device(), "claude")
            .unwrap()
            .is_none());
        state.proxy_service.stop().await.unwrap();
    }
}

#[tokio::test]
#[serial]
async fn operations_that_do_not_touch_the_list_keep_it() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(AppType::Claude, &stack_rows(), "a").await;
    set_member(&state, "kimi", true).await;
    let stack = stack_state();

    // 一个不带 `stack` 的 pending（旧版本写的、或者换路由这类操作）前滚时不清名单。
    commit_state(
        &state,
        &AppType::Claude,
        &PendingTarget::mode(mode(&AppType::Claude)),
    )
    .unwrap();
    enter(&state, &AppType::Claude, false).await.expect("enter");
    exit(&state, &AppType::Claude).await.expect("exit");
    assert_eq!(stack_state(), stack);
}

#[tokio::test]
#[serial]
async fn editing_or_deleting_an_stacked_provider_rewrites_the_contract() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(AppType::Claude, &stack_rows(), "a").await;
    enter(&state, &AppType::Claude, true).await.expect("enter");
    set_member(&state, "kimi", true).await;

    let mut kimi = state
        .db
        .get_provider_by_id("kimi", "claude")
        .unwrap()
        .unwrap();
    kimi.settings_config["env"][CLAUDE_MAX_CONTEXT_ENV] = json!("64000");
    ProviderService::update(&state, AppType::Claude, None, kimi).expect("update kimi");
    assert_eq!(settings()["env"][CLAUDE_MAX_CONTEXT_ENV], "64000");

    ProviderService::delete(&state, AppType::Claude, "kimi").expect("delete kimi");
    let env = settings()["env"].clone();
    assert_eq!(
        picker(),
        Some(vec!["ccs-claude-a--claude-sonnet-4-6".to_string()]),
        "a still publishes"
    );
    assert!(env.get(CLAUDE_MAX_CONTEXT_ENV).is_none(), "{env}");
    assert!(state
        .db
        .get_provider_by_id("kimi", "claude")
        .unwrap()
        .is_none());
    let stack = stack_state();
    assert_eq!(stack.members, vec!["a"]);
    assert_eq!(stack.key_of("kimi"), Some("kimi"), "the key stays taken");
}

#[tokio::test]
#[serial]
async fn the_first_model_of_the_defaults_list_leads_the_aliases() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(AppType::Claude, &stack_rows(), "a").await;
    enter(&state, &AppType::Claude, true).await.expect("enter");
    let mapped_contract = mode(&AppType::Claude).contract.unwrap();
    let sonnet = || settings()["env"]["ANTHROPIC_DEFAULT_SONNET_MODEL"].clone();
    assert_eq!(sonnet(), "ccs-claude-a--claude-sonnet-4-6");

    // 配了列表：整张照常发布，第一个占四档。
    let mut a = state.db.get_provider_by_id("a", "claude").unwrap().unwrap();
    a.meta.get_or_insert_with(Default::default).stack_models = serde_json::from_value(
        json!([{ "model": "a-vision", "displayName": "A Vision" }, { "model": "claude-sonnet-4-6" }]),
    )
    .unwrap();
    ProviderService::update(&state, AppType::Claude, None, a.clone()).expect("update a");
    let views = stack_views(&state, &AppType::Claude).unwrap().members;
    assert!(views[0].route);
    assert_eq!(
        views[0].model_ids,
        vec!["ccs-claude-a--a-vision", "ccs-claude-a--claude-sonnet-4-6"]
    );
    assert_eq!(sonnet(), "ccs-claude-a--a-vision");
    assert_eq!(
        settings()["env"]["ANTHROPIC_DEFAULT_HAIKU_MODEL_NAME"],
        "A Vision"
    );

    // 调整顺序就换了默认模型。
    a.meta
        .as_mut()
        .unwrap()
        .stack_models
        .as_mut()
        .unwrap()
        .reverse();
    ProviderService::update(&state, AppType::Claude, None, a.clone()).expect("reorder a");
    assert_eq!(sonnet(), "ccs-claude-a--claude-sonnet-4-6");

    // 用户清空了列表：什么都不发布，四档回到路由契约的写法。
    a.meta.as_mut().unwrap().stack_models = Some(Vec::new());
    ProviderService::update(&state, AppType::Claude, None, a.clone()).expect("clear a");
    let views = stack_views(&state, &AppType::Claude).unwrap().members;
    assert!(views[0].model_ids.is_empty());
    assert!(!sonnet().as_str().unwrap().starts_with("ccs-claude-"));

    // 没配列表：回到按映射发布，第一个是 `ANTHROPIC_MODEL`。
    a.meta.as_mut().unwrap().stack_models = None;
    ProviderService::update(&state, AppType::Claude, None, a).expect("unset a");
    assert_eq!(mode(&AppType::Claude).contract.unwrap(), mapped_contract);
}

#[tokio::test]
#[serial]
async fn routing_mode_keeps_the_claude_aliases() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(AppType::Claude, &stack_rows(), "a").await;
    set_member(&state, "kimi", true).await;
    enter(&state, &AppType::Claude, false)
        .await
        .expect("routing");
    let env = settings()["env"].clone();
    assert_eq!(env["ANTHROPIC_DEFAULT_SONNET_MODEL"], "claude-sonnet-5");
    assert_eq!(env["ANTHROPIC_DEFAULT_HAIKU_MODEL"], "claude-haiku-4-5");
    assert_eq!(picker(), None);
}
