#![cfg(test)]
use super::*;
use serde_json::json;

fn provider(id: &str, name: &str, icon: Option<&str>, env: Value) -> Provider {
    let mut provider = Provider::with_id(
        id.to_string(),
        name.to_string(),
        json!({ "env": env }),
        None,
    );
    provider.icon = icon.map(str::to_string);
    provider
}

#[test]
fn keys_come_from_the_icon_then_the_name() {
    let mut stack = StackState::default();
    let kimi = provider("a", "Kimi For Coding", Some("kimi"), json!({}));
    let named = provider("b", "My Relay 2.0!", None, json!({}));
    let chinese = provider("c1b2c3d4-e5f6", "智谱", None, json!({}));
    let blank_icon = provider("d", "DeepSeek", Some("  "), json!({}));

    assert_eq!(allocate_key(&mut stack, &kimi), "kimi");
    assert_eq!(allocate_key(&mut stack, &named), "my-relay-2-0");
    assert_eq!(allocate_key(&mut stack, &chinese), "pc1b2c3");
    assert_eq!(allocate_key(&mut stack, &blank_icon), "deepseek");
}

#[test]
fn keys_never_contain_the_separators_and_stay_short() {
    for text in ["a--b", "a/b", "--edge--", "UPPER__lower", &"x".repeat(80)] {
        let key = slug(text);
        assert!(!key.contains("--") && !key.contains('/'), "{text} → {key}");
        assert!(
            !key.starts_with('-') && !key.ends_with('-'),
            "{text} → {key}"
        );
        assert!(key.len() <= KEY_MAX_LEN, "{text} → {key}");
    }
    assert_eq!(slug("UPPER__lower"), "upper-lower");
}

#[test]
fn a_key_stays_with_its_provider_forever() {
    let mut stack = StackState::default();
    let a = provider("a", "Kimi", Some("kimi"), json!({}));
    let b = provider("b", "Kimi Coding Plan", Some("kimi"), json!({}));

    assert_eq!(allocate_key(&mut stack, &a), "kimi");
    stack.members.push("a".to_string());
    // A 移除（登记簿保留）后，同图标的 B 拿不到 A 的 key。
    stack.members.clear();
    assert_eq!(allocate_key(&mut stack, &b), "kimi-2");
    // A 重新加入，拿回原来的 key。
    assert_eq!(allocate_key(&mut stack, &a), "kimi");
    assert_eq!(stack.keys.len(), 2);
}

#[test]
fn claude_ids_round_trip() {
    let claude = AppType::Claude;
    for (model, one_m) in [
        ("kimi-k3", false),
        ("glm-5.2", true),
        ("vendor/model", false),
        ("model--with--dashes", true),
    ] {
        let id = encode(&claude, "kimi", model, one_m);
        assert_eq!(
            decode(&claude, &id),
            Decoded::Stack {
                key: "kimi",
                model,
                one_m
            },
            "{id}"
        );
    }
    // 标记大小写不敏感。
    assert_eq!(
        decode(&claude, "ccs-claude-k--m[1m]"),
        Decoded::Stack {
            key: "k",
            model: "m",
            one_m: true
        }
    );
}

#[test]
fn codex_ids_round_trip() {
    let codex = AppType::Codex;
    let id = encode(&codex, "deepseek", "deepseek/deepseek-v4-pro", false);
    assert_eq!(id, "ccs-deepseek/deepseek/deepseek-v4-pro");
    assert_eq!(
        decode(&codex, &id),
        Decoded::Stack {
            key: "deepseek",
            model: "deepseek/deepseek-v4-pro",
            one_m: false
        }
    );
}

#[test]
fn plain_ids_and_other_apps_are_not_decoded() {
    let (claude, codex) = (AppType::Claude, AppType::Codex);
    assert_eq!(decode(&claude, "claude-sonnet-5"), Decoded::Plain);
    assert_eq!(decode(&claude, "kimi-k3"), Decoded::Plain);
    // 路由那家自己的 `deepseek/…` 不被同名的 Stack key 截走。
    assert_eq!(decode(&codex, "deepseek/deepseek-v4-pro"), Decoded::Plain);
    assert_eq!(decode(&codex, "ccs-without-separator"), Decoded::Plain);
    assert_eq!(
        decode(&AppType::ClaudeDesktop, "ccs-claude-k--m"),
        Decoded::Plain
    );
    assert_eq!(decode(&AppType::GrokBuild, "ccs-k/m"), Decoded::Plain);
}

#[test]
fn reserved_ids_that_do_not_split_are_malformed() {
    let (claude, codex) = (AppType::Claude, AppType::Codex);
    assert_eq!(decode(&claude, "ccs-claude-kimi"), Decoded::Malformed);
    assert_eq!(decode(&claude, "ccs-claude---m"), Decoded::Malformed);
    assert_eq!(decode(&claude, "ccs-claude-k--"), Decoded::Malformed);
    assert_eq!(decode(&codex, "ccs-/m"), Decoded::Malformed);
    assert_eq!(decode(&codex, "ccs-k/"), Decoded::Malformed);
}

#[test]
fn claude_rows_publish_each_model_once() {
    let row = provider(
        "p",
        "Zhipu",
        None,
        json!({
            "ANTHROPIC_MODEL": "glm-5.2",
            "ANTHROPIC_DEFAULT_OPUS_MODEL": "glm-5.2[1M]",
            "ANTHROPIC_DEFAULT_OPUS_MODEL_NAME": "GLM 5.2",
            "ANTHROPIC_DEFAULT_SONNET_MODEL": "glm-5.2",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL": "glm-4.7-air",
            "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "128000"
        }),
    );
    let models = claude_models("zhipu", &row);
    assert_eq!(
        models,
        vec![
            StackModel {
                id: "ccs-claude-zhipu--glm-5.2[1M]".to_string(),
                upstream: "glm-5.2[1M]".to_string(),
                name: "GLM 5.2".to_string(),
                display_name: "GLM 5.2（Zhipu）".to_string(),
                description: "glm-5.2 · 1M".to_string(),
                one_m: true,
                window: 128_000,
            },
            StackModel {
                id: "ccs-claude-zhipu--glm-4.7-air".to_string(),
                upstream: "glm-4.7-air".to_string(),
                name: "glm-4.7-air".to_string(),
                display_name: "glm-4.7-air（Zhipu）".to_string(),
                description: "glm-4.7-air · 128K".to_string(),
                one_m: false,
                window: 128_000,
            },
        ]
    );
    let bare = provider("q", "Bare", None, json!({ "ANTHROPIC_AUTH_TOKEN": "sk" }));
    assert!(claude_models("bare", &bare).is_empty());
    let default_window = provider("r", "R", None, json!({ "ANTHROPIC_MODEL": "m" }));
    assert_eq!(
        claude_models("r", &default_window)[0].window,
        CLAUDE_DEFAULT_WINDOW
    );
}

#[test]
fn the_description_names_the_upstream_model_and_its_window() {
    assert_eq!(model_description("kimi-k3", 256_000), "kimi-k3 · 256K");
    assert_eq!(model_description("kimi-k3", 262_144), "kimi-k3 · 262K");
    assert_eq!(model_description("glm-5.2", 1_000_000), "glm-5.2 · 1M");
    assert_eq!(model_description("glm-5.2", 1_050_000), "glm-5.2 · 1050K");
    assert_eq!(model_description("m", 0), "m");
}

fn with_stack_models(mut provider: Provider, models: Value) -> Provider {
    provider.meta = Some(crate::provider::ProviderMeta {
        stack_models: serde_json::from_value(models).unwrap(),
        ..Default::default()
    });
    provider
}

#[test]
fn an_emptied_list_publishes_nothing_and_an_unset_one_follows_the_mapping() {
    let mapped = provider("p", "Kimi", None, json!({ "ANTHROPIC_MODEL": "kimi-k3" }));
    let emptied = with_stack_models(mapped.clone(), json!([]));
    assert!(claude_models("kimi", &emptied).is_empty());
    assert_eq!(
        serde_json::to_value(emptied.meta.as_ref().unwrap()).unwrap()["stackModels"],
        json!([])
    );

    let unset = with_stack_models(mapped, Value::Null);
    assert_eq!(unset.meta.as_ref().unwrap().stack_models, None);
    let ids: Vec<String> = claude_models("kimi", &unset)
        .into_iter()
        .map(|model| model.id)
        .collect();
    assert_eq!(ids, vec!["ccs-claude-kimi--kimi-k3"]);
    let meta = serde_json::to_value(unset.meta.as_ref().unwrap()).unwrap();
    assert!(meta.get("stackModels").is_none());
}

#[test]
fn a_stack_model_list_replaces_the_mapping() {
    let row = with_stack_models(
        provider(
            "p",
            "Kimi",
            None,
            json!({
                "ANTHROPIC_MODEL": "kimi-k3",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL": "kimi-k3-turbo",
                "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "256000"
            }),
        ),
        json!([
            { "model": " kimi-k3 ", "displayName": "Kimi K3" },
            { "model": "kimi-k3-thinking", "displayName": " ", "oneM": true },
            { "model": "  " },
            { "model": "kimi-k3[1m]", "displayName": "ignored" }
        ]),
    );
    let summary: Vec<(String, String, String, bool, u64)> = claude_models("kimi", &row)
        .into_iter()
        .map(|model| {
            (
                model.id,
                model.upstream,
                model.display_name,
                model.one_m,
                model.window,
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            (
                "ccs-claude-kimi--kimi-k3[1M]".to_string(),
                "kimi-k3[1M]".to_string(),
                "Kimi K3（Kimi）".to_string(),
                true,
                256_000,
            ),
            (
                "ccs-claude-kimi--kimi-k3-thinking[1M]".to_string(),
                "kimi-k3-thinking[1M]".to_string(),
                "kimi-k3-thinking（Kimi）".to_string(),
                true,
                256_000,
            ),
        ]
    );
}

struct Fixture {
    _dir: tempfile::TempDir,
    store: DeviceStore,
    db: Database,
}

/// Claude Code、Codex 都在 Stack 模式。Claude 的 kimi、zhipu 在名单里；gone 登记过但已
/// 移除；deleted 在名单里但行已经删了。Codex 名单为空。
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = DeviceStore::at(dir.path());
    let db = Database::memory().unwrap();
    for row in [
        provider(
            "kimi",
            "Kimi",
            Some("kimi"),
            json!({ "ANTHROPIC_MODEL": "kimi-k3" }),
        ),
        provider(
            "zhipu",
            "Zhipu",
            None,
            json!({ "ANTHROPIC_MODEL": "glm-5.2[1M]" }),
        ),
        provider("gone", "Gone", None, json!({ "ANTHROPIC_MODEL": "g-1" })),
    ] {
        db.save_provider("claude", &row).unwrap();
    }
    state::update(&store, |live| {
        let claude = live.apps.entry("claude".to_string()).or_default();
        claude.mode = Some(state::Mode::Proxy);
        let stack = &mut claude.stack;
        stack.enabled = true;
        stack.members = ["kimi", "zhipu", "deleted"].map(str::to_string).to_vec();
        for id in ["kimi", "zhipu", "gone", "deleted"] {
            stack.keys.insert(id.to_string(), id.to_string());
        }
        let codex = live.apps.entry("codex".to_string()).or_default();
        codex.mode = Some(state::Mode::Proxy);
        codex.stack.enabled = true;
    })
    .unwrap();
    Fixture {
        _dir: dir,
        store,
        db,
    }
}

fn resolve_in(fx: &Fixture, app: AppType, model: &str) -> Resolved {
    resolve(&fx.db, &fx.store, &app, model).unwrap()
}

fn hit(resolved: Resolved) -> (String, String, String) {
    match resolved {
        Resolved::Hit(target) => (
            target.provider.id,
            target.upstream_model,
            target.original_model,
        ),
        other => panic!("expected a hit, got {other:?}"),
    }
}

fn miss(resolved: Resolved) -> StackMiss {
    match resolved {
        Resolved::Miss(miss) => miss,
        other => panic!("expected a miss, got {other:?}"),
    }
}

#[test]
fn a_claude_route_publishes_its_whole_list_and_leads_with_its_default() {
    let fx = fixture();
    let stack = state::stack(&fx.store, "claude").unwrap();
    let members = |route| published_members(&fx.db, &AppType::Claude, &stack, route).unwrap();
    let ids = |route| {
        claude_published(&members(route))
            .into_iter()
            .map(|model| model.id)
            .collect::<Vec<_>>()
    };
    // 路由那家照常发布，和不在代理模式时算出来的一样。
    let all = ids(None);
    assert!(all.contains(&"ccs-claude-kimi--kimi-k3".to_string()));
    assert_eq!(ids(Some("kimi")), all);
    assert_eq!(claude_route_default(&members(None)), None);
    let default = claude_route_default(&members(Some("zhipu"))).unwrap();
    assert_eq!(
        (default.id.as_str(), default.name.as_str()),
        ("ccs-claude-zhipu--glm-5.2[1M]", "glm-5.2")
    );

    // 界面上标出路由那家，它的模型 id 照常列出。
    let views =
        member_views(&super::members(&fx.db, &AppType::Claude, &stack, Some("kimi")).unwrap());
    let route_flags: Vec<(&str, bool, usize)> = views
        .iter()
        .map(|view| (view.provider_id.as_str(), view.route, view.model_ids.len()))
        .collect();
    assert_eq!(route_flags, vec![("kimi", true, 1), ("zhipu", false, 1)]);
}

#[test]
fn the_default_is_the_first_model_of_the_routes_list() {
    let fx = fixture();
    let kimi = with_stack_models(
        provider(
            "kimi",
            "Kimi",
            Some("kimi"),
            json!({ "ANTHROPIC_MODEL": "kimi-k3" }),
        ),
        json!([
            { "model": "kimi-k3-mini", "displayName": "K3 Mini" },
            { "model": "kimi-k3" }
        ]),
    );
    fx.db.save_provider("claude", &kimi).unwrap();
    let stack = state::stack(&fx.store, "claude").unwrap();
    let published = published_members(&fx.db, &AppType::Claude, &stack, Some("kimi")).unwrap();
    let default = claude_route_default(&published).unwrap();
    assert_eq!(
        (default.id.as_str(), default.name.as_str()),
        ("ccs-claude-kimi--kimi-k3-mini", "K3 Mini")
    );
    let ids: Vec<String> = claude_published(&published)
        .into_iter()
        .map(|model| model.id)
        .collect();
    assert_eq!(
        ids,
        vec![
            "ccs-claude-kimi--kimi-k3-mini".to_string(),
            "ccs-claude-kimi--kimi-k3".to_string(),
            "ccs-claude-zhipu--glm-5.2[1M]".to_string(),
        ]
    );
}

#[test]
fn stacked_ids_resolve_to_their_provider_and_upstream_model() {
    let fx = fixture();
    assert_eq!(
        hit(resolve_in(&fx, AppType::Claude, "ccs-claude-kimi--kimi-k3")),
        (
            "kimi".to_string(),
            "kimi-k3".to_string(),
            "ccs-claude-kimi--kimi-k3".to_string()
        )
    );
    // 行里带 1M 标记的模型：不管客户端发来的 id 带不带标记，上游都用行里的原值。
    for id in ["ccs-claude-zhipu--glm-5.2", "ccs-claude-zhipu--glm-5.2[1m]"] {
        assert_eq!(
            hit(resolve_in(&fx, AppType::Claude, id)).1,
            "glm-5.2[1M]",
            "{id}"
        );
    }
    // 行里已经没有的模型照原样发。
    assert_eq!(
        hit(resolve_in(&fx, AppType::Claude, "ccs-claude-kimi--kimi-k9")).1,
        "kimi-k9"
    );
}

#[test]
fn stacked_ids_that_cannot_be_resolved_never_fall_back_to_the_route() {
    let fx = fixture();
    let claude = |id| miss(resolve_in(&fx, AppType::Claude, id));
    assert_eq!(claude("ccs-claude-gone--g-1"), StackMiss::Removed);
    assert_eq!(claude("ccs-claude-deleted--d-1"), StackMiss::Deleted);
    assert_eq!(claude("ccs-claude-nobody--m"), StackMiss::Unknown);
    assert_eq!(claude("ccs-claude-kimi"), StackMiss::Unknown);
    // 名单为空（这个应用从没加过 Stack 模型）也一样报错。
    assert_eq!(
        miss(resolve_in(&fx, AppType::Codex, "ccs-kimi/kimi-k3")),
        StackMiss::Unknown
    );
    let message = StackMiss::Removed.message("ccs-claude-gone--g-1");
    assert!(message.contains("ccs-claude-gone--g-1"), "{message}");
}

#[test]
fn stacked_ids_are_rejected_outside_stack_mode() {
    let fx = fixture();
    let id = "ccs-claude-kimi--kimi-k3";
    assert!(matches!(
        resolve_in(&fx, AppType::Claude, id),
        Resolved::Hit(_)
    ));

    // 路由模式：名单和 key 都留着，客户端手里的旧 id 也不能转给名单里的那家。
    state::update(&fx.store, |live| {
        live.apps.get_mut("claude").unwrap().stack.enabled = false;
    })
    .unwrap();
    assert_eq!(
        miss(resolve_in(&fx, AppType::Claude, id)),
        StackMiss::StackOff
    );

    // 退回直连后附加位不动，同样不解析。
    state::update(&fx.store, |live| {
        let claude = live.apps.get_mut("claude").unwrap();
        claude.stack.enabled = true;
        claude.mode = Some(state::Mode::Direct);
    })
    .unwrap();
    assert_eq!(
        miss(resolve_in(&fx, AppType::Claude, id)),
        StackMiss::StackOff
    );
    let message = StackMiss::StackOff.message(id);
    assert!(message.contains(id), "{message}");
}

#[test]
fn codex_ids_resolve_to_the_catalog_model_and_leave_the_routes_names_alone() {
    let fx = fixture();
    let mut deepseek = provider("ds", "DeepSeek", Some("deepseek"), json!({}));
    deepseek.settings_config = json!({
        "auth": {},
        "config": "model = \"deepseek-v4-flash\"\n",
        "modelCatalog": { "models": [{ "model": "deepseek-v4-pro" }] },
    });
    fx.db.save_provider("codex", &deepseek).unwrap();
    state::update(&fx.store, |live| {
        let stack = &mut live.apps.entry("codex".to_string()).or_default().stack;
        stack.members = vec!["ds".to_string()];
        stack.keys.insert("deepseek".to_string(), "ds".to_string());
    })
    .unwrap();

    assert_eq!(
        codex_model_ids("deepseek", &deepseek),
        vec!["ccs-deepseek/deepseek-v4-pro"]
    );
    assert_eq!(
        hit(resolve_in(
            &fx,
            AppType::Codex,
            "ccs-deepseek/deepseek-v4-pro"
        )),
        (
            "ds".to_string(),
            "deepseek-v4-pro".to_string(),
            "ccs-deepseek/deepseek-v4-pro".to_string()
        )
    );
    // 路由那家自己的 `deepseek/...`（OpenRouter 写法）不带保留前缀，照旧走默认路由。
    assert!(matches!(
        resolve_in(&fx, AppType::Codex, "deepseek/deepseek-v4-pro"),
        Resolved::Plain
    ));
}

#[test]
fn plain_models_do_not_read_any_state() {
    let fx = fixture();
    // 状态文件坏了也不影响普通请求：不带保留前缀时根本不读。
    std::fs::write(fx.store.state_path(), "{ not json").unwrap();
    for (app, model) in [
        (AppType::Claude, "claude-sonnet-5"),
        (AppType::Claude, "kimi-k3"),
        (AppType::Codex, "deepseek/deepseek-v4-pro"),
        (AppType::ClaudeDesktop, "ccs-claude-kimi--kimi-k3"),
    ] {
        assert!(
            matches!(resolve_in(&fx, app, model), Resolved::Plain),
            "{model}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(fx.store.state_path()).unwrap(),
        "{ not json"
    );
}
