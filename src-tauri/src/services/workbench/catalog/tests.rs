use super::super::tests::{main_focus, workspace};
use super::*;
use crate::config::TestHomeGuard;
use axum::{
    extract::Json,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::post,
    Router,
};
use std::sync::atomic::AtomicBool;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn catalog514_one_use_project_consent_real_loopback_and_persistent_schema_drift() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let host = Host::default();
    let changed = Arc::new(AtomicBool::new(false));
    let toggle = changed.clone();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let app=Router::new().route("/mcp",post(move |headers:HeaderMap,Json(body):Json<Value>|{
        let tx=tx.clone();
        let changed=toggle.load(Ordering::SeqCst);
        async move {
            assert!(!headers.contains_key("authorization")&&!headers.contains_key("cookie"));
            let method=body["method"].as_str().unwrap();
            tx.send(method.to_owned()).unwrap();
            let result=match method{
                "initialize"=>json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"fixture","version":"1"}}),
                "notifications/initialized"=>return StatusCode::ACCEPTED.into_response(),
                "tools/list" if body["params"]["cursor"]=="next"=>json!({"tools":[{"name":"second","inputSchema":{"type":"object"}}]}),
                "tools/list"=>json!({"tools":[{"name":"first","description":if changed{"different"}else{"private-fixture-marker"},"inputSchema":{"type":"object"}}],"nextCursor":"next"}),
                _=>panic!("business method must not run")
            };
            Json(json!({"jsonrpc":"2.0","id":body["id"],"result":result})).into_response()
        }
    }));
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    let mut server: McpServer = serde_json::from_value(
        json!({"id":"fixture","name":"fixture","server":{"type":"http","url":url},"apps":{}}),
    )
    .unwrap();
    w.db.save_mcp_server(&server).unwrap();
    let token = |view: &Value| Uuid::parse_str(view["token"].as_str().unwrap()).unwrap();
    let probe = |host: &Host, token, explicit_consent| {
        w.probe_catalog(
            host,
            main_focus(),
            Probe {
                server_id: "fixture".into(),
                token,
                explicit_consent,
            },
        )
    };
    let first = w.catalog(&host, "fixture").unwrap();
    assert_eq!(first["state"], "unverified");
    assert_eq!(first["destination"], url.strip_suffix("/mcp").unwrap());
    assert!(first["budget"]["single"].is_null());
    assert!(probe(&host, token(&first), false).is_err());
    assert!(probe(&Host::default(), token(&first), true).is_err());
    assert!(rx.try_recv().is_err());
    let checked = probe(&host, token(&first), true).unwrap();
    assert_eq!(checked["state"], "verified", "{checked}");
    assert_eq!(checked["report"]["toolCount"], 2);
    assert_eq!(
        checked["budget"]["single"],
        checked["report"]["estimatedTokens"]
    );
    assert!(!checked.to_string().contains("private-fixture-marker"));
    assert!(probe(&host, token(&first), true).is_err());
    for expected in [
        "initialize",
        "notifications/initialized",
        "tools/list",
        "tools/list",
    ] {
        assert_eq!(rx.try_recv().unwrap(), expected);
    }
    assert!(rx.try_recv().is_err());
    let original = checked.clone();
    let mut y = server.clone();
    y.id = "unprobed".into();
    y.apps.codex = true;
    w.db.save_mcp_server(&y).unwrap();
    let pending = w.catalog(&host, "fixture").unwrap();
    assert_eq!(pending["budget"]["project"]["status"], "unknown");
    assert_eq!(pending["budget"]["global"]["status"], "unknown");
    y.apps.codex = false;
    w.db.save_mcp_server(&y).unwrap();
    changed.store(true, Ordering::SeqCst);
    let mut other = w.clone();
    other.id = Uuid::new_v4();
    other.scope = Some(Uuid::new_v4());
    let fresh = other.catalog(&host, "fixture").unwrap();
    let check = other
        .probe_catalog(
            &host,
            main_focus(),
            Probe {
                server_id: "fixture".into(),
                token: token(&fresh),
                explicit_consent: true,
            },
        )
        .unwrap();
    assert_eq!(check["state"], "schema_changed");
    let checked = w.catalog(&host, "fixture").unwrap();
    assert_eq!(checked["state"], "schema_changed");
    assert!(checked["budget"]["single"].is_null());
    let drift = probe(&host, token(&checked), true).unwrap();
    assert_eq!(drift["state"], "schema_changed");
    assert_eq!(
        drift["report"]["toolNamesDigest"],
        original["report"]["toolNamesDigest"]
    );
    assert_ne!(
        drift["report"]["schemaDigest"],
        original["report"]["schemaDigest"]
    );
    let reread = Workspace::open(w.db.clone())
        .unwrap()
        .catalog(&host, "fixture")
        .unwrap();
    assert_eq!(reread["state"], "schema_changed");
    changed.store(false, Ordering::SeqCst);
    let alias = w.catalog(&host, "unprobed").unwrap();
    let alias_result = w
        .probe_catalog(
            &host,
            main_focus(),
            Probe {
                server_id: "unprobed".into(),
                token: token(&alias),
                explicit_consent: true,
            },
        )
        .unwrap();
    assert_eq!(alias_result["state"], "schema_changed");
    let reread = w.catalog(&host, "fixture").unwrap();
    assert!(reread["budget"]["single"].is_null());
    server.server["headers"] = json!({"Authorization":"synthetic-marker"});
    w.db.save_mcp_server(&server).unwrap();
    assert!(probe(&host, token(&reread), true).is_err());
    let invalidated = w.catalog(&host, "fixture").unwrap();
    assert_eq!(invalidated["state"], "source_changed");
    assert!(invalidated["report"].is_null());
    assert!(invalidated["budget"]["single"].is_null());
    assert!(invalidated["token"].is_null());
    assert!(!invalidated.to_string().contains("synthetic-marker"));
}
