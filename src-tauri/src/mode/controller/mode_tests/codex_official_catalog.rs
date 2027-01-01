#![cfg(test)]
use super::*;

// ---- Stack 模型：Codex 官方做路由 ----

use crate::services::provider::codex_official_models::testing::{
    login as chatgpt, native_models, Calls, Fake,
};
use crate::services::provider::codex_official_models::{self as official_models, Fetch};
use crate::services::subscription::CodexKeychainLogin;

/// 换上假的官方接口；结束时换回来。
struct FakeModels {
    calls: Calls,
    now: Arc<std::sync::Mutex<u64>>,
    responses: Arc<std::sync::Mutex<Vec<Fetch>>>,
    keychain_reads: Arc<std::sync::atomic::AtomicUsize>,
}

impl Drop for FakeModels {
    fn drop(&mut self) {
        official_models::reset_test_env();
    }
}

const NOW: u64 = 1_800_000_000;

fn fake_models(
    responses: Vec<Fetch>,
    keychain: CodexKeychainLogin,
    on_fetch: Option<Box<dyn Fn() + Send + Sync>>,
) -> FakeModels {
    fake_models_sharing(
        responses,
        Arc::new(std::sync::Mutex::new(keychain)),
        on_fetch,
    )
}

/// 同 [`fake_models`]，钥匙串由调用方持有，可以在拉取时换掉。
fn fake_models_sharing(
    responses: Vec<Fetch>,
    keychain: Arc<std::sync::Mutex<CodexKeychainLogin>>,
    on_fetch: Option<Box<dyn Fn() + Send + Sync>>,
) -> FakeModels {
    let calls: Calls = Arc::default();
    let now = Arc::new(std::sync::Mutex::new(NOW));
    let responses = Arc::new(std::sync::Mutex::new(responses));
    let keychain_reads: Arc<std::sync::atomic::AtomicUsize> = Arc::default();
    Fake {
        version: Some("0.158.0".to_string()),
        responses: responses.clone(),
        bundled: None,
        keychain,
        keychain_reads: keychain_reads.clone(),
        now: now.clone(),
        calls: calls.clone(),
        on_fetch,
    }
    .install();
    FakeModels {
        calls,
        now,
        responses,
        keychain_reads,
    }
}

fn official_list(extra: &[(&str, i64)]) -> Fetch {
    let mut slugs = vec![("gpt-6-sol", 4), ("gpt-5.5", 12)];
    slugs.extend_from_slice(extra);
    Fetch::Models {
        models: native_models(&slugs),
        etag: Some("\"e1\"".to_string()),
    }
}

fn codex_official_stack_rows() -> Vec<Provider> {
    let mut rows = vec![codex_official()];
    rows.extend(codex_stack_rows());
    rows
}

#[tokio::test]
#[serial]
async fn codex_official_route_lists_every_official_model_before_the_stacked_ones() {
    let _home = Home::new();
    let alice = chatgpt("ws", "alice");
    seed_codex("", Some(&alice));
    let auth_bytes = fs::read(codex_auth_path()).unwrap();
    let fake = fake_models(vec![official_list(&[])], CodexKeychainLogin::Missing, None);
    let official = crate::database::CODEX_OFFICIAL_PROVIDER_ID;
    let state = state_with(AppType::Codex, &codex_official_stack_rows(), official).await;
    enter(&state, &AppType::Codex, true).await.expect("enter");
    assert!(
        fake.calls.lock().unwrap().is_empty(),
        "no stacked models, no fetch"
    );

    set_codex_member(&state, "deepseek", true).await;
    assert_eq!(
        catalog_slugs(),
        vec!["gpt-6-sol", "gpt-5.5", "ccs-deepseek/deepseek-v4-pro"]
    );
    let catalog = codex_catalog();
    let sol = &catalog["models"][0];
    // 原生字段保留，旧的指令字段补上。
    assert_eq!(sol["comp_hash"], "3000");
    assert_eq!(sol["base_instructions"], "T");
    // 取列表用的是 Codex 实际会用的登录；整个过程不写 auth.json。
    assert_eq!(
        fake.calls.lock().unwrap().clone(),
        vec![("ws|sub:alice".to_string(), "0.158.0".to_string(), None)]
    );
    assert_eq!(fs::read(codex_auth_path()).unwrap(), auth_bytes);
    assert!(stack_views(&state, &AppType::Codex)
        .unwrap()
        .notice
        .is_none());

    // 后台检查：一小时后是新的，不联网；七小时后刷新，列表变了就重写目录。
    *fake.now.lock().unwrap() = NOW + 3600;
    check_codex_official_models(&state).await;
    assert_eq!(fake.calls.lock().unwrap().len(), 1);
    *fake.now.lock().unwrap() = NOW + 7 * 3600;
    fake.responses
        .lock()
        .unwrap()
        .push(official_list(&[("gpt-6-luna", 5)]));
    check_codex_official_models(&state).await;
    assert_eq!(
        fake.calls.lock().unwrap().last().unwrap().2.as_deref(),
        Some("\"e1\""),
        "the refresh revalidates with the etag"
    );
    assert!(catalog_slugs().contains(&"gpt-6-luna".to_string()));

    // 名单清空：不再写目录。
    set_codex_member(&state, "deepseek", false).await;
    assert!(codex_doc().get("model_catalog_json").is_none());
    exit(&state, &AppType::Codex).await.expect("exit");
    assert_eq!(fs::read(codex_auth_path()).unwrap(), auth_bytes);
}

/// 列表变了而重写失败（这里是 config.toml 恰好解析不了）：缓存已经是新的，下一次检查
/// 不再联网、拿到的也不会是「列表变了」，但仍按缓存补写客户端文件。
#[tokio::test]
#[serial]
async fn codex_a_failed_rewrite_after_a_refresh_is_retried_at_the_next_check() {
    let _home = Home::new();
    seed_codex("", Some(&chatgpt("ws", "alice")));
    let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let break_config: Box<dyn Fn() + Send + Sync> = {
        let fetches = fetches.clone();
        Box::new(move || {
            // 第二次拉取（后台刷新）时 config.toml 恰好坏了。
            if fetches.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1 {
                fs::write(codex_config_path(), "model = [\n").unwrap();
            }
        })
    };
    let fake = fake_models(
        vec![official_list(&[]), official_list(&[("gpt-6-luna", 5)])],
        CodexKeychainLogin::Missing,
        Some(break_config),
    );
    let official = crate::database::CODEX_OFFICIAL_PROVIDER_ID;
    let state = state_with(AppType::Codex, &codex_official_stack_rows(), official).await;
    enter(&state, &AppType::Codex, true).await.expect("enter");
    set_codex_member(&state, "deepseek", true).await;
    let good = codex_text();

    *fake.now.lock().unwrap() = NOW + 7 * 3600;
    check_codex_official_models(&state).await;
    assert_eq!(fake.calls.lock().unwrap().len(), 2);
    assert!(!catalog_slugs().contains(&"gpt-6-luna".to_string()));

    fs::write(codex_config_path(), &good).unwrap();
    check_codex_official_models(&state).await;
    assert_eq!(fake.calls.lock().unwrap().len(), 2, "the cache is fresh");
    assert!(catalog_slugs().contains(&"gpt-6-luna".to_string()));

    // 补写成功后标记清掉：再检查什么都不做。
    let written = codex_text();
    check_codex_official_models(&state).await;
    assert_eq!(codex_text(), written);
}

#[tokio::test]
#[serial]
async fn codex_a_login_that_changes_before_the_write_stops_it() {
    let _home = Home::new();
    seed_codex("", Some(&chatgpt("ws", "alice")));
    // 拿锁前按 alice 取了列表，之后 Codex 恰好换成同一工作区的 bob 登录。
    let _fake = fake_models(
        vec![official_list(&[])],
        CodexKeychainLogin::Missing,
        Some(Box::new(|| {
            fs::write(codex_auth_path(), chatgpt("ws", "bob").to_string()).unwrap();
        })),
    );
    let official = crate::database::CODEX_OFFICIAL_PROVIDER_ID;
    let state = state_with(AppType::Codex, &codex_official_stack_rows(), official).await;
    enter(&state, &AppType::Codex, true).await.expect("enter");
    let before = codex_text();

    let error = set_stack_member(&state, &AppType::Codex, "deepseek", true)
        .await
        .expect_err("login changed");
    assert!(!error.partial, "{}", error.message);
    assert_eq!(codex_text(), before);
    assert!(!crate::codex_config::get_codex_model_catalog_path().exists());
    assert!(stack_state_of(&AppType::Codex).members.is_empty());
}

/// 钥匙串不归写锁管：按 alice 取列表的时候 Codex 在钥匙串里换成了 bob，不能把 alice
/// 的列表写给 bob。
#[tokio::test]
#[serial]
async fn codex_a_keychain_login_that_changes_during_the_fetch_stops_the_write() {
    let _home = Home::new();
    seed_codex("cli_auth_credentials_store = \"keyring\"\n", None);
    let keychain = Arc::new(std::sync::Mutex::new(CodexKeychainLogin::Found(chatgpt(
        "ws", "alice",
    ))));
    let switched = keychain.clone();
    let fake = fake_models_sharing(
        vec![official_list(&[])],
        keychain,
        Some(Box::new(move || {
            *switched.lock().unwrap() = CodexKeychainLogin::Found(chatgpt("ws", "bob"));
        })),
    );
    let official = crate::database::CODEX_OFFICIAL_PROVIDER_ID;
    let state = state_with(AppType::Codex, &codex_official_stack_rows(), official).await;
    enter(&state, &AppType::Codex, true).await.expect("enter");
    let before = codex_text();

    let error = set_stack_member(&state, &AppType::Codex, "deepseek", true)
        .await
        .expect_err("login changed");
    assert!(!error.partial, "{}", error.message);
    assert_eq!(fake.calls.lock().unwrap()[0].0, "ws|sub:alice");
    assert_eq!(codex_text(), before);
    assert!(!crate::codex_config::get_codex_model_catalog_path().exists());
    assert!(stack_state_of(&AppType::Codex).members.is_empty());

    // 重试按 bob 重新取。
    *fake.responses.lock().unwrap() = vec![official_list(&[])];
    set_codex_member(&state, "deepseek", true).await;
    assert_eq!(fake.calls.lock().unwrap()[1].0, "ws|sub:bob");
    assert!(catalog_slugs().contains(&"gpt-6-sol".to_string()));
}

#[tokio::test]
#[serial]
async fn codex_the_login_comes_from_where_codex_keeps_it() {
    let _home = Home::new();
    let official = crate::database::CODEX_OFFICIAL_PROVIDER_ID;

    // keyring：auth.json 里残留 alice，Codex 用的是钥匙串里的 bob。
    seed_codex(
        "cli_auth_credentials_store = \"keyring\"\n",
        Some(&chatgpt("ws", "alice")),
    );
    let fake = fake_models(
        vec![official_list(&[])],
        CodexKeychainLogin::Found(chatgpt("ws", "bob")),
        None,
    );
    let state = state_with(AppType::Codex, &codex_official_stack_rows(), official).await;
    enter(&state, &AppType::Codex, true).await.expect("enter");
    set_codex_member(&state, "deepseek", true).await;
    assert_eq!(fake.calls.lock().unwrap()[0].0, "ws|sub:bob");
    // 预测登录读一次，取完列表再读一次给拿锁后的核对用；写锁里不读。
    assert_eq!(
        fake.keychain_reads
            .load(std::sync::atomic::Ordering::SeqCst),
        2
    );
    exit(&state, &AppType::Codex).await.expect("exit");
    set_codex_member(&state, "deepseek", false).await;
    drop(fake);

    // auto：钥匙串读不出来（Windows，或访问被拒）时不知道 Codex 用的是谁，
    // 不拿 auth.json 里的 alice 顶替。
    seed_codex(
        "cli_auth_credentials_store = \"auto\"\n",
        Some(&chatgpt("ws", "alice")),
    );
    let fake = fake_models(vec![official_list(&[])], CodexKeychainLogin::Unknown, None);
    enter(&state, &AppType::Codex, true).await.expect("enter");
    set_codex_member(&state, "deepseek", true).await;
    assert!(fake.calls.lock().unwrap().is_empty());
    assert_eq!(
        stack_views(&state, &AppType::Codex).unwrap().notice,
        Some("officialModelsUnavailable")
    );
    exit(&state, &AppType::Codex).await.expect("exit");
    set_codex_member(&state, "deepseek", false).await;
    drop(fake);

    // auto：钥匙串里确定没有，Codex 退回 auth.json。
    seed_codex(
        "cli_auth_credentials_store = \"auto\"\n",
        Some(&chatgpt("ws", "alice")),
    );
    let fake = fake_models(vec![official_list(&[])], CodexKeychainLogin::Missing, None);
    enter(&state, &AppType::Codex, true).await.expect("enter");
    set_codex_member(&state, "deepseek", true).await;
    assert_eq!(fake.calls.lock().unwrap()[0].0, "ws|sub:alice");
    exit(&state, &AppType::Codex).await.expect("exit");
    set_codex_member(&state, "deepseek", false).await;
    drop(fake);

    // ephemeral：登录从不落盘，不拉取；没有自带列表时 Stack 模型暂不可用，也不写目录。
    seed_codex(
        "cli_auth_credentials_store = \"ephemeral\"\n",
        Some(&chatgpt("ws", "alice")),
    );
    let fake = fake_models(vec![official_list(&[])], CodexKeychainLogin::Missing, None);
    enter(&state, &AppType::Codex, true).await.expect("enter");
    set_codex_member(&state, "deepseek", true).await;
    assert!(fake.calls.lock().unwrap().is_empty());
    assert!(codex_doc().get("model_catalog_json").is_none());
    assert_eq!(
        stack_views(&state, &AppType::Codex).unwrap().notice,
        Some("officialModelsUnavailable")
    );
}

#[tokio::test]
#[serial]
async fn codex_switching_back_to_official_uses_the_login_it_will_restore() {
    let _home = Home::new();
    set_preservation(false);
    seed_codex("", Some(&chatgpt("ws", "alice")));
    let fake = fake_models(vec![official_list(&[])], CodexKeychainLogin::Missing, None);
    let state = state_with(AppType::Codex, &codex_official_stack_rows(), "a").await;
    // 直连切到第三方：原生登录仍留在 auth.json。
    ProviderService::switch(&state, AppType::Codex, "a").expect("direct a");
    assert!(
        codex_auth_path().exists(),
        "source selection preserves auth.json"
    );
    set_codex_member(&state, "deepseek", true).await;
    enter(&state, &AppType::Codex, true).await.expect("enter");
    assert!(fake.calls.lock().unwrap().is_empty(), "third-party route");

    // 换路由到官方卡：列表按现有 alice 登录获取，不恢复历史登录。
    let official = crate::database::CODEX_OFFICIAL_PROVIDER_ID;
    ProviderService::switch(&state, AppType::Codex, official).expect("route to official");
    assert_eq!(fake.calls.lock().unwrap()[0].0, "ws|sub:alice");
    assert!(catalog_slugs().contains(&"gpt-6-sol".to_string()));
    let restored: Value = crate::config::read_json_file(&codex_auth_path()).unwrap();
    assert_eq!(restored["tokens"]["account_id"], "ws");
}
