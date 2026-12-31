#![cfg(test)]
use super::*;

#[tokio::test]
#[serial]
async fn gemini_proxy_contract_keeps_the_other_env_lines() {
    let _home = Home::new();
    let env_path = crate::gemini_config::get_gemini_env_path();
    fs::create_dir_all(env_path.parent().unwrap()).unwrap();
    fs::write(
        &env_path,
        "# my notes\nGEMINI_SANDBOX=true\nGEMINI_API_KEY=real-key\nGOOGLE_GEMINI_BASE_URL=https://g.example\n",
    )
    .unwrap();
    let row = Provider::with_id(
        "g".to_string(),
        "G".to_string(),
        json!({ "env": {
            "GEMINI_API_KEY": "real-key",
            "GOOGLE_GEMINI_BASE_URL": "https://g.example"
        }}),
        None,
    );
    let state = state_with(AppType::Gemini, &[row], "g").await;

    enter(&state, &AppType::Gemini, false).await.expect("enter");
    let proxy_url = state.proxy_service.build_proxy_urls().await.unwrap().0;
    assert_eq!(
        fs::read_to_string(&env_path).unwrap(),
        format!(
            "# my notes\nGEMINI_SANDBOX=true\nGEMINI_API_KEY=PROXY_MANAGED\nGOOGLE_GEMINI_BASE_URL={proxy_url}\n"
        )
    );
    exit(&state, &AppType::Gemini).await.expect("exit");
    let text = fs::read_to_string(&env_path).unwrap();
    assert!(text.contains("GEMINI_API_KEY=real-key"), "{text}");
    assert!(!text.contains("PROXY_MANAGED"), "{text}");
}

/// 代理换了端口：一个应用重写失败（配置文件解析不了），其余接上代理的应用照样按新
/// 地址重写，失败的应用在报错里。
#[tokio::test]
#[serial]
async fn a_new_proxy_address_reaches_every_app_even_if_one_fails() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    seed_gemini(
        "GEMINI_API_KEY=real-key\nGOOGLE_GEMINI_BASE_URL=https://g.example\n",
        "{}",
    );
    let state = state_with(
        AppType::Claude,
        &[claude("a", "https://a.example", json!({}))],
        "a",
    )
    .await;
    let row = gemini(
        "g",
        json!({ "GEMINI_API_KEY": "real-key", "GOOGLE_GEMINI_BASE_URL": "https://g.example" }),
        json!({}),
    );
    state.db.save_provider("gemini", &row).unwrap();
    state.db.set_current_provider("gemini", "g").unwrap();
    crate::settings::set_current_provider(&AppType::Gemini, Some("g")).unwrap();
    enter(&state, &AppType::Claude, false)
        .await
        .expect("enter claude");
    enter(&state, &AppType::Gemini, false)
        .await
        .expect("enter gemini");
    let old_url = state.proxy_service.build_proxy_urls().await.unwrap().0;

    fs::write(settings_path(), "not json").unwrap();
    let mut config = state.db.get_proxy_config().await.unwrap();
    config.listen_port = 0;
    assert!(state.proxy_service.update_config(&config).await.unwrap());
    let new_url = state.proxy_service.build_proxy_urls().await.unwrap().0;
    assert_ne!(new_url, old_url);

    let error = resync_routes(&state).await.expect_err("claude fails");
    assert!(error.starts_with("claude:"), "{error}");
    assert!(
        gemini_env().contains(&format!("GOOGLE_GEMINI_BASE_URL={new_url}\n")),
        "{}",
        gemini_env()
    );
    state.proxy_service.stop().await.unwrap();
}

// ===== Gemini CLI =====

const GEMINI_USER_ENV: &str = "# my notes\nGEMINI_SANDBOX=docker\nGEMINI_API_KEY=key-a\nDEBUG=1\nGOOGLE_GEMINI_BASE_URL=https://a.example\nGEMINI_MODEL=m-a\n";
const GEMINI_USER_SETTINGS: &str = r#"{
  "model": {
    "name": "m-a",
    "compressionThreshold": 0.5
  },
  "security": {
    "auth": {
      "selectedType": "gemini-api-key"
    }
  },
  "mcpServers": {
    "fs": {
      "command": "fs"
    }
  }
}
"#;

fn gemini_env_path() -> std::path::PathBuf {
    crate::gemini_config::get_gemini_env_path()
}

fn gemini_settings_path() -> std::path::PathBuf {
    crate::gemini_config::get_gemini_settings_path()
}

fn seed_gemini(env: &str, settings: &str) {
    fs::create_dir_all(gemini_env_path().parent().unwrap()).unwrap();
    fs::write(gemini_env_path(), env).unwrap();
    fs::write(gemini_settings_path(), settings).unwrap();
}

fn gemini_env() -> String {
    fs::read_to_string(gemini_env_path()).unwrap()
}

fn gemini_settings() -> Value {
    serde_json::from_slice(&fs::read(gemini_settings_path()).unwrap()).unwrap()
}

/// `.env` 里用户自己的行（注释、非关键字段），按原顺序。
fn gemini_user_lines(text: &str) -> Vec<String> {
    text.lines()
        .filter(|line| {
            line.split_once('=')
                .is_none_or(|(key, _)| !crate::live::floor::gemini_floor_env(key.trim()))
        })
        .map(str::to_string)
        .collect()
}

fn gemini(id: &str, env: Value, config: Value) -> Provider {
    Provider::with_id(
        id.to_string(),
        id.to_uppercase(),
        json!({ "env": env, "config": config }),
        None,
    )
}

fn gemini_a_vertex() -> [Provider; 2] {
    [
        gemini(
            "a",
            json!({
                "GEMINI_API_KEY": "key-a",
                "GOOGLE_GEMINI_BASE_URL": "https://a.example",
                "GEMINI_MODEL": "m-a"
            }),
            json!({ "model": { "name": "m-a" } }),
        ),
        gemini(
            "vertex",
            json!({
                "GOOGLE_GENAI_USE_VERTEXAI": "true",
                "GOOGLE_CLOUD_PROJECT": "p"
            }),
            json!({}),
        ),
    ]
}

#[tokio::test]
#[serial]
async fn gemini_switch_rejects_corrupt_settings_without_changing_env_or_pointer() {
    let _home = Home::new();
    seed_gemini(GEMINI_USER_ENV, "{ invalid json");
    let state = state_with(AppType::Gemini, &gemini_a_vertex(), "a").await;
    assert!(ProviderService::switch(&state, AppType::Gemini, "vertex").is_err());
    assert_eq!(gemini_env(), GEMINI_USER_ENV);
    assert_eq!(
        fs::read_to_string(gemini_settings_path()).unwrap(),
        "{ invalid json"
    );
    assert_eq!(direct(&state, &AppType::Gemini).as_deref(), Some("a"));
}

#[tokio::test]
#[serial]
async fn gemini_switch_replaces_only_key_fields_and_round_trips() {
    let _home = Home::new();
    seed_gemini(GEMINI_USER_ENV, GEMINI_USER_SETTINGS);
    let state = state_with(AppType::Gemini, &gemini_a_vertex(), "a").await;

    ProviderService::switch(&state, AppType::Gemini, "vertex").expect("to vertex");
    assert_eq!(
        gemini_env(),
        "# my notes\nGEMINI_SANDBOX=docker\nDEBUG=1\nGOOGLE_GENAI_USE_VERTEXAI=true\nGOOGLE_CLOUD_PROJECT=p\n"
    );
    assert_eq!(
        gemini_settings(),
        json!({
            "model": { "compressionThreshold": 0.5 },
            "security": { "auth": { "selectedType": "gemini-api-key" } },
            "mcpServers": { "fs": { "command": "fs" } }
        })
    );

    ProviderService::switch(&state, AppType::Gemini, "a").expect("back to a");
    let env = gemini_env();
    assert_eq!(gemini_user_lines(&env), gemini_user_lines(GEMINI_USER_ENV));
    for line in [
        "GEMINI_API_KEY=key-a",
        "GOOGLE_GEMINI_BASE_URL=https://a.example",
        "GEMINI_MODEL=m-a",
    ] {
        assert!(env.contains(line), "{env}");
    }
    assert!(!env.contains("VERTEX"), "{env}");
    assert_eq!(
        gemini_settings(),
        serde_json::from_str::<Value>(GEMINI_USER_SETTINGS).unwrap()
    );
    assert_eq!(direct(&state, &AppType::Gemini).as_deref(), Some("a"));
}

#[tokio::test]
#[serial]
async fn gemini_official_switch_selects_the_google_login() {
    let _home = Home::new();
    seed_gemini(GEMINI_USER_ENV, GEMINI_USER_SETTINGS);
    let [a, _] = gemini_a_vertex();
    let mut official = gemini("google", json!({}), json!({}));
    official.category = Some("official".to_string());
    let state = state_with(AppType::Gemini, &[a, official], "a").await;

    ProviderService::switch(&state, AppType::Gemini, "google").expect("to official");
    assert_eq!(gemini_env(), "# my notes\nGEMINI_SANDBOX=docker\nDEBUG=1\n");
    assert_eq!(
        gemini_settings()["security"]["auth"]["selectedType"],
        json!("oauth-personal")
    );
    assert!(gemini_settings()["model"].get("name").is_none());
}

#[tokio::test]
#[serial]
async fn gemini_proxy_contract_follows_the_route_model_and_skips_same_contract_routes() {
    let _home = Home::new();
    seed_gemini(GEMINI_USER_ENV, GEMINI_USER_SETTINGS);
    let [a, _] = gemini_a_vertex();
    let mut b = a.clone();
    b.id = "b".to_string();
    b.settings_config["env"]["GEMINI_API_KEY"] = json!("key-b");
    b.settings_config["env"]["GOOGLE_GEMINI_BASE_URL"] = json!("https://b.example");
    let state = state_with(AppType::Gemini, &[a, b], "a").await;

    enter(&state, &AppType::Gemini, false).await.expect("enter");
    let proxy_url = state.proxy_service.build_proxy_urls().await.unwrap().0;
    let env = gemini_env();
    assert!(env.contains("GEMINI_API_KEY=PROXY_MANAGED"), "{env}");
    assert!(
        env.contains(&format!("GOOGLE_GEMINI_BASE_URL={proxy_url}")),
        "{env}"
    );
    assert!(env.contains("GEMINI_MODEL=m-a"), "{env}");
    assert_eq!(gemini_user_lines(&env), gemini_user_lines(GEMINI_USER_ENV));

    // b 的模型名和 a 一样：契约相同，客户端文件不读也不写。
    let before = fs::read(gemini_env_path()).unwrap();
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(gemini_env_path(), fs::Permissions::from_mode(0o000)).unwrap();
    }
    ProviderService::switch(&state, AppType::Gemini, "b").expect("route to b");
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(gemini_env_path(), fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert_eq!(fs::read(gemini_env_path()).unwrap(), before);
    assert_eq!(in_use(&state, &AppType::Gemini).as_deref(), Some("b"));

    exit(&state, &AppType::Gemini).await.expect("exit");
    let env = gemini_env();
    assert!(env.contains("GEMINI_API_KEY=key-a"), "{env}");
    assert!(!env.contains(PROXY_TOKEN_PLACEHOLDER), "{env}");
    assert_eq!(gemini_user_lines(&env), gemini_user_lines(GEMINI_USER_ENV));
}

#[tokio::test]
#[serial]
async fn gemini_editor_saves_key_fields_to_the_row_and_global_edits_to_live() {
    let _home = Home::new();
    seed_gemini(GEMINI_USER_ENV, GEMINI_USER_SETTINGS);
    let state = state_with(AppType::Gemini, &gemini_a_vertex(), "a").await;

    let a = state.db.get_provider_by_id("a", "gemini").unwrap().unwrap();
    let view = ProviderService::editor_view(&state, AppType::Gemini, &a.settings_config, None)
        .expect("view");
    assert_eq!(view.settings["env"]["GEMINI_SANDBOX"], json!("docker"));
    assert_eq!(
        view.settings["config"]["mcpServers"]["fs"]["command"],
        json!("fs")
    );

    let mut edited = view.settings.clone();
    edited["env"]["GEMINI_API_KEY"] = json!("key-a2");
    edited["env"]["DEBUG"] = json!("2");
    edited["config"]["ui"] = json!({ "theme": "dark" });
    let mut row = a.clone();
    row.settings_config = edited;
    ProviderService::update_from_editor(
        &state,
        AppType::Gemini,
        Some("a"),
        row,
        Some(crate::services::provider::EditorSave {
            base: view.settings.clone(),
            draft: None,
            on_conflict: Default::default(),
        }),
    )
    .expect("save");

    let env = gemini_env();
    assert!(
        env.contains("GEMINI_API_KEY=key-a2") && env.contains("DEBUG=2"),
        "{env}"
    );
    assert_eq!(gemini_settings()["ui"], json!({ "theme": "dark" }));
    let saved = state.db.get_provider_by_id("a", "gemini").unwrap().unwrap();
    assert_eq!(
        saved.settings_config["env"]["GEMINI_API_KEY"],
        json!("key-a2")
    );
    assert!(saved.settings_config["env"].get("DEBUG").is_none());
    assert!(saved.settings_config["config"].get("ui").is_none());

    // 编辑非当前的 vertex：live 的关键字段不动，全局改动照写。
    let vertex = state
        .db
        .get_provider_by_id("vertex", "gemini")
        .unwrap()
        .unwrap();
    let view = ProviderService::editor_view(&state, AppType::Gemini, &vertex.settings_config, None)
        .expect("view vertex");
    assert!(view.settings["env"].get("GEMINI_API_KEY").is_none());
    let mut edited = view.settings.clone();
    edited["env"]["GOOGLE_CLOUD_PROJECT"] = json!("p2");
    edited["env"]["DEBUG"] = json!("3");
    let mut row = vertex.clone();
    row.settings_config = edited;
    ProviderService::update_from_editor(
        &state,
        AppType::Gemini,
        Some("vertex"),
        row,
        Some(crate::services::provider::EditorSave {
            base: view.settings,
            draft: None,
            on_conflict: Default::default(),
        }),
    )
    .expect("save vertex");
    let env = gemini_env();
    assert!(
        env.contains("GEMINI_API_KEY=key-a2") && env.contains("DEBUG=3"),
        "{env}"
    );
    assert!(!env.contains("GOOGLE_CLOUD_PROJECT"), "{env}");
    let saved = state
        .db
        .get_provider_by_id("vertex", "gemini")
        .unwrap()
        .unwrap();
    assert_eq!(
        saved.settings_config["env"]["GOOGLE_CLOUD_PROJECT"],
        json!("p2")
    );
}

#[tokio::test]
#[serial]
async fn gemini_add_dialog_first_provider_writes_key_fields_and_sets_the_pointer() {
    let _home = Home::new();
    seed_gemini(GEMINI_USER_ENV, GEMINI_USER_SETTINGS);
    let state = state_without_providers().await;

    let draft = Provider::with_id(
        "c".to_string(),
        "C".to_string(),
        json!({ "env": {
            "GEMINI_API_KEY": "key-c",
            "GOOGLE_GEMINI_BASE_URL": "https://c.example",
            "GEMINI_MODEL": "m-c",
        }, "config": {} }),
        None,
    );
    let view = ProviderService::editor_view(&state, AppType::Gemini, &draft.settings_config, None)
        .expect("view c");
    assert_eq!(view.settings["env"]["GEMINI_SANDBOX"], json!("docker"));
    let mut edited = view.settings.clone();
    edited["env"]["DEBUG"] = json!("5");
    edited["config"]["ui"] = json!({ "theme": "dark" });
    add_from_editor(&state, AppType::Gemini, draft, edited, view.settings).expect("add c");

    let env = gemini_env();
    assert!(
        env.contains("GEMINI_API_KEY=key-c")
            && env.contains("GEMINI_MODEL=m-c")
            && env.contains("DEBUG=5")
            && env.contains("# my notes"),
        "{env}"
    );
    assert_eq!(gemini_settings()["ui"], json!({ "theme": "dark" }));
    assert_eq!(
        crate::mode::current::provider_for(
            &state.db,
            &AppType::Gemini,
            crate::mode::current::Purpose::Direct
        )
        .unwrap()
        .as_deref(),
        Some("c")
    );
    let c = state.db.get_provider_by_id("c", "gemini").unwrap().unwrap();
    assert!(c.settings_config["env"].get("DEBUG").is_none());
    assert!(c.settings_config["config"].get("ui").is_none());
}
