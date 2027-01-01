#![cfg(test)]
use super::*;
use serde_json::json;

fn row(auth: Value, config: &str) -> Value {
    json!({ "auth": auth, "config": config })
}

fn project(settings: &Value) -> Result<CodexProjection, AppError> {
    CodexProjection::of(&RowInput {
        settings,
        official: false,
        proxy_injected_oauth: false,
    })
}

fn custom(projection: &CodexProjection) -> (&Table, RouteAuth) {
    match &projection.route {
        Route::Custom { table, auth } => (table, *auth),
        other => panic!("expected custom route, got {other:?}"),
    }
}

const RELAY: &str = "model_provider = \"relay\"\nmodel = \"gpt-5\"\n\n[model_providers.relay]\nname = \"Relay\"\nbase_url = \"https://relay.example/v1\"\nwire_api = \"responses\"\nrequires_openai_auth = true\n";

#[test]
fn requires_openai_auth_follows_the_login_only_for_own_credentials() {
    for (auth, login, expected) in [
        (RouteAuth::Bearer, true, true),
        (RouteAuth::Bearer, false, false),
        (RouteAuth::EnvKey, true, true),
        (RouteAuth::EnvKey, false, false),
        (RouteAuth::Headers, true, false),
        (RouteAuth::Headers, false, false),
        (RouteAuth::None, true, false),
        (RouteAuth::None, false, false),
    ] {
        assert_eq!(
            requires_openai_auth(auth, login),
            expected,
            "{auth:?} {login}"
        );
    }
}

#[test]
fn a_third_party_row_is_normalized_into_the_custom_route_with_its_key() {
    let settings = row(json!({ "OPENAI_API_KEY": "sk-relay" }), RELAY);
    let projection = project(&settings).unwrap();
    let (table, auth) = custom(&projection);
    assert_eq!(auth, RouteAuth::Bearer);
    assert_eq!(
        table
            .get("experimental_bearer_token")
            .and_then(Item::as_str),
        Some("sk-relay")
    );
    assert_eq!(table.get("name").and_then(Item::as_str), Some("Relay"));
    assert_eq!(projection.top[0].0, "model");
}

#[test]
fn a_table_with_its_own_credentials_gets_no_key() {
    for extra in [
        "env_key = \"RELAY_KEY\"",
        "http_headers = { Authorization = \"Bearer x\" }",
    ] {
        let config = format!(
                "model_provider = \"relay\"\n[model_providers.relay]\nname = \"R\"\nbase_url = \"https://r.example\"\n{extra}\n"
            );
        let settings = row(json!({ "OPENAI_API_KEY": "sk" }), &config);
        let projection = project(&settings).unwrap();
        let (table, _) = custom(&projection);
        assert!(table.get("experimental_bearer_token").is_none(), "{extra}");
    }
}

#[test]
fn requires_openai_auth_does_not_stop_the_key_injection() {
    let config = "model_provider = \"relay\"\n[model_providers.relay]\nname = \"R\"\nbase_url = \"https://r.example\"\nrequires_openai_auth = true\nhttp_headers = { Authorization = \"Bearer x\" }\n";
    let settings = row(json!({ "OPENAI_API_KEY": "sk" }), config);
    let projection = project(&settings).unwrap();
    let (table, auth) = custom(&projection);
    assert_eq!(auth, RouteAuth::Bearer);
    assert!(table.get("experimental_bearer_token").is_some());
}

#[test]
fn legacy_shapes_become_the_custom_route() {
    let reroute = row(
        json!({ "OPENAI_API_KEY": "sk" }),
        "openai_base_url = \"https://legacy.example/v1\"\nmodel = \"m\"\n",
    );
    let projection = project(&reroute).unwrap();
    let (table, _) = custom(&projection);
    assert_eq!(
        table.get("base_url").and_then(Item::as_str),
        Some("https://legacy.example/v1")
    );

    let reserved = row(
            json!({ "OPENAI_API_KEY": "sk" }),
            "model_provider = \"openai\"\n[model_providers.openai]\nbase_url = \"https://stale.example\"\nwire_api = \"chat\"\n",
        );
    let projection = project(&reserved).unwrap();
    let (table, _) = custom(&projection);
    assert_eq!(
        table.get("wire_api").and_then(Item::as_str),
        Some("responses")
    );
    assert_eq!(table.get("name").and_then(Item::as_str), Some("Custom"));
}

fn apply(route: RouteWrite, live: &str) -> DocumentMut {
    let patch = CodexConfigPatch {
        top: Vec::new(),
        nested: Vec::new(),
        exclusive: Vec::new(),
        outgoing: Vec::new(),
        route,
        catalog: false,
        retired: Vec::new(),
    };
    let mut doc = live.parse::<DocumentMut>().unwrap();
    patch
        .apply_to(Path::new("config.toml"), &mut doc)
        .expect("apply");
    doc
}

const PROXY: &str = "http://127.0.0.1:15721/v1";

fn official_proxy(unified: bool) -> RouteWrite {
    RouteWrite::OfficialProxy {
        base_url: PROXY.to_string(),
        unified,
    }
}

#[test]
fn the_official_proxy_route_stays_in_the_built_in_openai_bucket() {
    // 旧版写的 fyagent-official 表删掉；第三方留下的 custom 表改成休眠形态。
    let live = "model_provider = \"fyagent-official\"\nopenai_base_url = \"https://stale.example/v1\"\nmodel = \"gpt-5.5\"\n\n[model_providers.fyagent-official]\nname = \"OpenAI\"\nbase_url = \"http://127.0.0.1:15721/v1\"\nrequires_openai_auth = true\n\n[model_providers.custom]\nname = \"custom\"\nbase_url = \"https://relay.example/v1\"\nexperimental_bearer_token = \"sk-relay\"\n";
    let doc = apply(official_proxy(false), live);
    assert!(doc.get("model_provider").is_none(), "{doc}");
    assert_eq!(doc["openai_base_url"].as_str(), Some(PROXY));
    let providers = doc["model_providers"].as_table().unwrap();
    assert!(!providers.contains_key(OFFICIAL_PROXY_ROUTE_ID), "{doc}");
    let dormant = providers[ROUTE_ID].as_table().unwrap();
    assert_eq!(dormant["base_url"].as_str(), Some(PROXY));
    assert_eq!(
        dormant["experimental_bearer_token"].as_str(),
        Some(PROXY_TOKEN_PLACEHOLDER)
    );
    assert!(!doc.to_string().contains("sk-relay"));

    // 已有的改道原位改值，重写不挪位置。
    let settled = "openai_base_url = \"http://127.0.0.1:15721/v1\"\napproval_policy = \"never\"\n";
    assert_eq!(apply(official_proxy(false), settled).to_string(), settled);

    // 没有 model_providers 时不建表。
    let bare = apply(official_proxy(false), "model = \"gpt-5.5\"\n");
    assert!(bare.get("model_providers").is_none(), "{bare}");
    assert_eq!(bare["openai_base_url"].as_str(), Some(PROXY));
}

#[test]
fn the_unified_official_proxy_route_is_a_custom_mirror_of_the_proxy() {
    for live in [
        "model = \"gpt-5.5\"\n",
        "openai_base_url = \"http://127.0.0.1:15721/v1\"\n",
    ] {
        let doc = apply(official_proxy(true), live);
        assert_eq!(doc["model_provider"].as_str(), Some(ROUTE_ID), "{doc}");
        assert!(doc.get("openai_base_url").is_none(), "{doc}");
        let mirror = doc["model_providers"][ROUTE_ID].as_table().unwrap();
        assert_eq!(mirror["name"].as_str(), Some("OpenAI"));
        assert_eq!(mirror["base_url"].as_str(), Some(PROXY));
        assert_eq!(mirror["requires_openai_auth"].as_bool(), Some(true));
        assert_eq!(mirror["supports_websockets"].as_bool(), Some(false));
        assert!(mirror.get("experimental_bearer_token").is_none());
    }
}

#[test]
fn leaving_the_official_proxy_route_drops_the_reroute() {
    let proxied = apply(official_proxy(false), "model = \"gpt-5.5\"\n").to_string();
    let direct = apply(
        RouteWrite::Official {
            dormant_base_url: PROXY.to_string(),
        },
        &proxied,
    );
    assert!(direct.get("openai_base_url").is_none(), "{direct}");
    assert!(direct.get("model_provider").is_none(), "{direct}");

    let mut relay = Table::new();
    relay.insert("name", toml_edit::value("relay"));
    relay.insert("base_url", toml_edit::value("https://relay.example/v1"));
    let third_party = apply(RouteWrite::Custom(relay), &proxied);
    assert!(
        third_party.get("openai_base_url").is_none(),
        "{third_party}"
    );
    assert_eq!(third_party["model_provider"].as_str(), Some(ROUTE_ID));
}

#[test]
fn rows_that_would_send_the_official_login_to_a_third_party_are_refused() {
    let keyless = row(json!({}), RELAY);
    assert!(project(&keyless).is_err());
    let reroute = row(
        json!({}),
        "openai_base_url = \"https://legacy.example/v1\"\n",
    );
    assert!(project(&reroute).is_err());
    let key_without_slot = row(
        json!({ "OPENAI_API_KEY": "sk" }),
        "model_provider = \"relay\"\nmodel = \"m\"\n",
    );
    assert!(project(&key_without_slot).is_err());

    // 代理注入凭据的 OAuth 卡本来就没有 Key：放行，且不带 requires_openai_auth。
    let oauth = CodexProjection::of(&RowInput {
        settings: &keyless,
        official: false,
        proxy_injected_oauth: true,
    })
    .unwrap();
    let (table, auth) = custom(&oauth);
    assert_eq!(auth, RouteAuth::None);
    assert!(table.get("requires_openai_auth").is_none());

    // 只有 model、没有路由的卡：有意放行（带 Key 也一样，Key 没有第三方地址可发）。
    for auth in [json!({}), json!({ "OPENAI_API_KEY": "sk" })] {
        let model_only = row(auth, "model = \"m\"\n");
        assert!(matches!(
            project(&model_only).unwrap().route,
            Route::Default
        ));
    }
}
