use super::*;

#[test]
fn extract_gemini_common_config_strips_credentials_keeps_shareable() {
    // Gemini 的共享片段会被 deep-merge 回**其它** Gemini 供应商的 env
    // (live.rs::apply_common_config_to_settings)，因此任何凭据都不得进入片段。
    // 之前这里只硬编码跳过 GEMINI_API_KEY/GOOGLE_GEMINI_BASE_URL，而
    // GOOGLE_API_KEY 是 provider.rs 认可的一等 Gemini 凭据 → 会泄露到别的供应商。
    let settings = json!({
        "env": {
            "GEMINI_API_KEY": "g-gem",
            "GEMINI_MODEL": "gemini-2.5-pro",
            "GOOGLE_CLOUD_PROJECT": "provider-project",
            "GEMINI_CLI_USE_COMPUTE_ADC": "true",
            "GOOGLE_API_KEY": "g-legacy-real-key",
            "GOOGLE_GEMINI_BASE_URL": "https://gemini.example",
            "GOOGLE_APPLICATION_CREDENTIALS": "/path/creds.json",
            "SOME_PROXY_AUTH_TOKEN": "tok-proxy",
            // 可共享的非机密配置必须保留
            "GEMINI_TIMEOUT_MS": "30000"
        }
    });

    let snippet =
        ProviderService::extract_common_config_snippet_from_settings(AppType::Gemini, &settings)
            .expect("extract should work");
    let value: Value = serde_json::from_str(&snippet).expect("snippet is valid JSON");

    for leaked in [
        "GEMINI_API_KEY",
        "GEMINI_MODEL",
        "GOOGLE_GEMINI_BASE_URL",
        "GOOGLE_CLOUD_PROJECT",
        "GEMINI_CLI_USE_COMPUTE_ADC",
        "GOOGLE_API_KEY",
        "GOOGLE_APPLICATION_CREDENTIALS",
        "SOME_PROXY_AUTH_TOKEN",
    ] {
        assert!(
            value.get(leaked).is_none(),
            "provider field {leaked} must not leak into the shared Gemini snippet"
        );
    }
    assert_eq!(
        value.get("GEMINI_TIMEOUT_MS").and_then(|v| v.as_str()),
        Some("30000"),
        "shareable non-secret config must be preserved"
    );
}

/// 造一个「已被污染」的现场：片段里带 A 账号的凭据 + 一个合法可共享键。
#[test]
fn sensitive_key_matcher_covers_common_credential_namings() {
    for key in [
        // 裸 `_KEY`：最常见的写法，却曾被"只枚举 `_API_KEY` 这些子类"漏在外面
        "OPENAI_KEY",
        "GROQ_KEY",
        "XAI_KEY",
        // 不带分隔符的复合写法
        "VOLC_ACCESSKEY",
        "ALIYUN_SECRETKEY",
        "SOME_APITOKEN",
        // personal access token：既不含 TOKEN 也不含 KEY
        "GITHUB_PAT",
        "gitlab_pat",
        // 口令类缩写
        "MYSQL_PWD",
        "DB_PASS",
        "GPG_PASSPHRASE",
        "AWS_CREDS",
    ] {
        assert!(
            ProviderService::is_sensitive_config_key(key),
            "{key} must be treated as a credential"
        );
    }

    // 后缀必须带下划线，不能把正常配置一起卷进来
    for key in [
        "PATH",
        "OLDPWD",
        "GEMINI_COMPAT",
        "SSL_BYPASS",
        "GEMINI_TIMEOUT_MS",
        "CLAUDE_CODE_MAX_OUTPUT_TOKENS",
    ] {
        assert!(
            !ProviderService::is_sensitive_config_key(key),
            "{key} is ordinary shareable config and must not be stripped"
        );
    }
}

#[tokio::test]
#[serial]
async fn scrub_gemini_removes_leaked_credentials_from_snippet_and_providers() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    let db = Arc::new(Database::memory().expect("init db"));
    let state = AppState::new(db.clone());
    seed_leaked_gemini_state(&db);

    ProviderService::scrub_leaked_gemini_common_config(&state)
        .await
        .expect("scrub must succeed");

    // 片段：凭据清掉，可共享配置保留
    let snippet = db
        .get_config_snippet("gemini")
        .expect("read snippet")
        .expect("snippet must still exist");
    let snippet: Value = serde_json::from_str(&snippet).expect("valid json");
    assert!(snippet.get("GOOGLE_API_KEY").is_none());
    assert!(snippet.get("SOME_PROXY_AUTH_TOKEN").is_none());
    assert_eq!(
        snippet.get("GEMINI_TIMEOUT_MS").and_then(Value::as_str),
        Some("30000"),
        "shareable config must survive the scrub"
    );

    // 受害者 B：扩散过去的那一份被清掉
    let providers = db.get_all_providers("gemini").expect("providers");
    let victim_env = &providers["b"].settings_config["env"];
    assert!(
        victim_env.get("GOOGLE_API_KEY").is_none(),
        "leaked key must be removed from the victim provider"
    );
    assert_eq!(
        victim_env.get("GEMINI_TIMEOUT_MS").and_then(Value::as_str),
        Some("30000"),
        "non-credential config must not be touched"
    );
}

#[tokio::test]
#[serial]
async fn scrub_gemini_keeps_a_providers_own_differently_valued_key() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    let db = Arc::new(Database::memory().expect("init db"));
    let state = AppState::new(db.clone());
    seed_leaked_gemini_state(&db);

    ProviderService::scrub_leaked_gemini_common_config(&state)
        .await
        .expect("scrub must succeed");

    // 这条最容易写错成「按键名一刀切」：C 自己的密钥值与片段不同，是它自己的凭据
    let providers = db.get_all_providers("gemini").expect("providers");
    assert_eq!(
        providers["c"].settings_config["env"]
            .get("GOOGLE_API_KEY")
            .and_then(Value::as_str),
        Some("key-C-owned"),
        "a provider's own key must not be deleted by name matching"
    );
}

#[tokio::test]
#[serial]
async fn scrub_gemini_audit_records_key_names_but_never_values() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    let db = Arc::new(Database::memory().expect("init db"));
    let state = AppState::new(db.clone());
    seed_leaked_gemini_state(&db);

    ProviderService::scrub_leaked_gemini_common_config(&state)
        .await
        .expect("scrub must succeed");

    let audit_text = db
        .get_setting("gemini_common_config_scrub_audit_v1")
        .expect("read audit")
        .expect("an audit record must exist so the deletion is not silent");

    // 值绝不能进这条记录：`settings` 会随 WebDAV/S3 同步上传，留值等于把一次
    // 清除换成一份跨设备扩散、没有界面入口、永不过期的明文副本。
    assert!(
        !audit_text.contains("key-A-leaked") && !audit_text.contains("tok-A-leaked"),
        "the audit record must never carry credential values: {audit_text}"
    );

    // 但必须说清楚删了什么、从哪删的，否则用户只能靠翻日志
    let audit: Value = serde_json::from_str(&audit_text).expect("audit is JSON");
    let removed: Vec<&str> = audit["removedFromSnippet"]
        .as_array()
        .expect("removedFromSnippet array")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        removed.contains(&"GOOGLE_API_KEY") && removed.contains(&"SOME_PROXY_AUTH_TOKEN"),
        "every key removed from the snippet must be named: {audit}"
    );
    let victim = audit["providers"]
        .as_array()
        .expect("providers array")
        .iter()
        .find(|entry| entry["id"] == json!("b"))
        .expect("every provider whose config gets rewritten must be recorded");
    assert_eq!(
        victim["removedKeys"],
        json!(["GOOGLE_API_KEY"]),
        "the record must name what was taken from each provider: {audit}"
    );
}

#[tokio::test]
#[serial]
async fn scrub_gemini_never_overwrites_an_existing_audit_record() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    let db = Arc::new(Database::memory().expect("init db"));
    let state = AppState::new(db.clone());
    seed_leaked_gemini_state(&db);

    // 上一轮改到一半就中止的情形：完成标记没置位，下次启动会重跑，但那时
    // 读到的"原始状态"已经残缺。无条件覆盖会拿残缺记录盖掉第一轮那份完整的。
    db.set_setting(
        "gemini_common_config_scrub_audit_v1",
        "{\"from\":\"an earlier, complete run\"}",
    )
    .expect("seed an existing audit record");

    ProviderService::scrub_leaked_gemini_common_config(&state)
        .await
        .expect("scrub must succeed");

    assert_eq!(
        db.get_setting("gemini_common_config_scrub_audit_v1")
            .expect("read audit")
            .as_deref(),
        Some("{\"from\":\"an earlier, complete run\"}"),
        "an audit record from an earlier run must survive a retry"
    );
}

#[tokio::test]
#[serial]
async fn scrub_gemini_cleans_the_live_env_without_a_current_provider() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    let db = Arc::new(Database::memory().expect("init db"));
    let state = AppState::new(db.clone());
    seed_leaked_gemini_state(&db);

    // 没有当前供应商——这正是 sync_current_provider_for_app 直接返回 Ok 而
    // 根本不写文件的分支。此时 live 若清不掉，片段又已被清空，下次切换的
    // backfill 就会把残留永久写进受害供应商的配置。
    write_gemini_env(&HashMap::from([
        ("GOOGLE_API_KEY".to_string(), "key-A-leaked".to_string()),
        ("GEMINI_TIMEOUT_MS".to_string(), "30000".to_string()),
        // 只存在于 live 的手工修改：定向删除必须保住它，全量重投影会抹掉
        (
            "HTTPS_PROXY".to_string(),
            "http://127.0.0.1:7890".to_string(),
        ),
    ]))
    .expect("seed live env");

    ProviderService::scrub_leaked_gemini_common_config(&state)
        .await
        .expect("scrub must succeed");

    let live = crate::gemini_config::read_gemini_env().expect("read live env");
    assert!(
        !live.contains_key("GOOGLE_API_KEY"),
        "the leaked credential must be gone from ~/.gemini/.env: {live:?}"
    );
    assert_eq!(
        live.get("HTTPS_PROXY").map(String::as_str),
        Some("http://127.0.0.1:7890"),
        "a hand-added live-only var must survive targeted removal: {live:?}"
    );
}

#[tokio::test]
#[serial]
async fn scrub_gemini_live_cleanup_preserves_the_rest_of_the_env_file() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    let db = Arc::new(Database::memory().expect("init db"));
    let state = AppState::new(db.clone());
    seed_leaked_gemini_state(&db);

    // 这是一次用户没主动触发的启动期清理，不该顺手重写与泄漏无关的内容。
    // read→HashMap→write 的往返会把注释、空行、无法识别的行全丢掉并按键名重排。
    let original = "\
# my own notes
GOOGLE_API_KEY=key-C-owned

GOOGLE_API_KEY=key-A-leaked
this line is not KEY=VALUE at all
GEMINI_TIMEOUT_MS=30000
";
    crate::gemini_config::write_gemini_env_text_atomic(original).expect("seed live env");

    ProviderService::scrub_leaked_gemini_common_config(&state)
        .await
        .expect("scrub must succeed");

    let raw = std::fs::read_to_string(crate::gemini_config::get_gemini_env_path())
        .expect("read live env");
    assert!(
        !raw.contains("key-A-leaked"),
        "the leaked line must be gone: {raw:?}"
    );
    assert!(
        raw.contains("# my own notes"),
        "comments must survive a targeted removal: {raw:?}"
    );
    assert!(
        raw.contains("this line is not KEY=VALUE at all"),
        "unparseable lines must survive a targeted removal: {raw:?}"
    );
    // 被泄漏值遮住的那条重新生效——正是想要的结果，遮住它的恰恰是泄漏值
    assert_eq!(
        crate::gemini_config::read_gemini_env()
            .expect("read live env")
            .get("GOOGLE_API_KEY")
            .map(String::as_str),
        Some("key-C-owned"),
        "only the matching line may be dropped: {raw:?}"
    );
}

#[tokio::test]
#[serial]
async fn scrub_gemini_aborts_before_clearing_the_snippet_when_the_live_backup_fails() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    let db = Arc::new(Database::memory().expect("init db"));
    let state = AppState::new(db.clone());
    seed_leaked_gemini_state(&db);

    // 关代理时这份快照会被原样写回 live。若清不动它却照样清了片段、置了完成标记，
    // 代理一停凭据就复活，而一次性标记保证不会再清第二次。
    db.save_live_backup("gemini", "}not json{")
        .await
        .expect("seed backup");

    let result = ProviderService::scrub_leaked_gemini_common_config(&state).await;
    assert!(
        result.is_err(),
        "a backup that cannot be cleaned must abort the scrub"
    );

    // 片段是「该剥哪些键」的唯一知识来源，中止后必须原样留着，否则下次重试
    // 会因为 poison 为空而直接短路，反倒把标记置上
    let snippet = db
        .get_config_snippet("gemini")
        .expect("read snippet")
        .expect("snippet must still exist");
    assert!(
        snippet.contains("key-A-leaked"),
        "the snippet must be left intact so the next boot can retry: {snippet}"
    );
    assert!(
        db.get_setting("gemini_common_config_credentials_scrubbed_v1")
            .expect("read flag")
            .is_none(),
        "the one-shot flag must not be set when the scrub aborted"
    );
}

#[tokio::test]
#[serial]
async fn scrub_gemini_leaves_no_residue_for_backfill_to_persist() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    let db = Arc::new(Database::memory().expect("init db"));
    let state = AppState::new(db.clone());
    seed_leaked_gemini_state(&db);

    ProviderService::scrub_leaked_gemini_common_config(&state)
        .await
        .expect("scrub must succeed");

    // 顺序陷阱回归：如果只清了片段，切走供应商时 remove_common_config_from_settings
    // 就不再认识这个键，live 里的残留会被 backfill 永久写进供应商配置。
    // 清理必须是原子的——清完之后，任何地方都不该再有那个值。
    let snippet = db
        .get_config_snippet("gemini")
        .expect("read snippet")
        .unwrap_or_default();
    assert!(!snippet.contains("key-A-leaked"));

    for (id, provider) in db.get_all_providers("gemini").expect("providers") {
        assert!(
            !provider
                .settings_config
                .to_string()
                .contains("key-A-leaked"),
            "provider '{id}' still carries the leaked value"
        );
    }
}

#[tokio::test]
#[serial]
async fn scrub_gemini_is_idempotent_and_skips_on_second_run() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    let db = Arc::new(Database::memory().expect("init db"));
    let state = AppState::new(db.clone());
    seed_leaked_gemini_state(&db);

    ProviderService::scrub_leaked_gemini_common_config(&state)
        .await
        .expect("first run");

    // 第二次必须是 no-op：用户清理后重新填的凭据不能被再抹一遍
    db.set_config_snippet(
        "gemini",
        Some(json!({"GOOGLE_API_KEY": "restored"}).to_string()),
    )
    .expect("user re-adds a value");

    ProviderService::scrub_leaked_gemini_common_config(&state)
        .await
        .expect("second run");

    let snippet = db
        .get_config_snippet("gemini")
        .expect("read snippet")
        .expect("snippet exists");
    assert!(
        snippet.contains("restored"),
        "the one-shot flag must prevent a second scrub: {snippet}"
    );
}
