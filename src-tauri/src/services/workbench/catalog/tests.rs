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
use ring::signature::{Ed25519KeyPair, KeyPair};
use std::{
    fmt::Write as _,
    path::Path,
    sync::atomic::{AtomicBool, AtomicUsize},
};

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
    // A matrix read must not spend, revoke or mint the user's probe ticket.
    let projection = |context: &Workspace, expected: &str| {
        let view = context.catalog_drift().unwrap();
        let entries = view["entries"].as_array().unwrap();
        assert_eq!(view["scope"], json!(context.scope));
        assert_eq!(view.as_object().unwrap().len(), 2);
        assert_eq!(
            entries.iter().find(|e| e["serverId"] == "fixture").unwrap(),
            &json!({"serverId":"fixture","state":expected})
        );
        assert!(!view.to_string().contains("synthetic-marker"));
    };
    projection(&w, "unknown");
    assert_eq!(first["state"], "unverified");
    assert_eq!(first["destination"], url.strip_suffix("/mcp").unwrap());
    assert!(first["budget"]["single"].is_null());
    assert!(probe(&host, token(&first), false).is_err());
    assert!(probe(&Host::default(), token(&first), true).is_err());
    assert!(rx.try_recv().is_err());
    let checked = probe(&host, token(&first), true).unwrap();
    assert_eq!(checked["state"], "verified", "{checked}");
    projection(&w, "current");
    let mut detached = w.clone();
    detached.scope = None;
    assert!(detached.catalog_drift().is_err());
    let mut modified = server.clone();
    modified.server["headers"] = json!({"X-Test":"synthetic-marker"});
    w.db.save_mcp_server(&modified).unwrap();
    projection(&w, "changed");
    w.db.save_mcp_server(&server).unwrap();
    projection(&w, "current");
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
    projection(&other, "unknown");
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
    projection(&w, "changed");
    projection(&other, "changed");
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
    projection(&w, "changed");
    assert!(invalidated["report"].is_null());
    assert!(invalidated["budget"]["single"].is_null());
    assert!(invalidated["token"].is_null());
    assert!(!invalidated.to_string().contains("synthetic-marker"));
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn signed_team_package(
    seed: u8,
    org: Uuid,
    generation: u64,
    expires_at_ms: u64,
    revoked: bool,
    bans: Value,
) -> Vec<u8> {
    let pair = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
    let rules = if revoked {
        json!([])
    } else {
        json!([{"id": Uuid::new_v4(), "key": "保密", "text": "勿包含姓名", "required": true}])
    };
    let body = json!({
        "schema": 1,
        "organizationId": org,
        "generation": generation,
        "issuedAtMs": now() - 120_000,
        "expiresAtMs": expires_at_ms,
        "revoked": revoked,
        "rules": rules,
        "bans": if revoked { json!([]) } else { bans },
    });
    let content = body.to_string();
    let sig = pair.sign(&[b"fyagent-team-v1\0".as_slice(), content.as_bytes()].concat());
    serde_json::to_vec(&json!({
        "publicKey": hex_lower(pair.public_key().as_ref()),
        "signature": hex_lower(sig.as_ref()),
        "content": content,
    }))
    .unwrap()
}

fn install_team_package(w: &Workspace, host: &Host, dir: &Path, name: &str, bytes: &[u8]) -> Value {
    let path = dir.join(format!("{name}.json"));
    std::fs::write(&path, bytes).unwrap();
    let preview = w.preview_team(host, main_focus(), &path).unwrap();
    let accept: team::Accept = serde_json::from_value(json!({
        "token": preview["token"],
        "fingerprint": preview["proposed"]["fingerprint"],
    }))
    .unwrap();
    w.accept_team(host, main_focus(), accept).unwrap()
}

async fn loopback_catalog_fixture() -> (
    String,
    String,
    Arc<AtomicUsize>,
    tokio::sync::mpsc::UnboundedReceiver<String>,
) {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let app = Router::new().route(
        "/mcp",
        post(move |headers: HeaderMap, Json(body): Json<Value>| {
            let tx = tx.clone();
            let counter = counter.clone();
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                assert!(!headers.contains_key("authorization") && !headers.contains_key("cookie"));
                let method = body["method"].as_str().unwrap();
                tx.send(method.to_owned()).unwrap();
                let result = match method {
                    "initialize" => json!({
                        "protocolVersion": "2025-11-25",
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "fixture", "version": "1"}
                    }),
                    "notifications/initialized" => return StatusCode::ACCEPTED.into_response(),
                    "tools/list" if body["params"]["cursor"] == "next" => json!({
                        "tools": [{"name": "second", "inputSchema": {"type": "object"}}]
                    }),
                    "tools/list" => json!({
                        "tools": [{
                            "name": "first",
                            "description": "private-fixture-marker",
                            "inputSchema": {"type": "object"}
                        }],
                        "nextCursor": "next"
                    }),
                    _ => panic!("business method must not run"),
                };
                Json(json!({"jsonrpc": "2.0", "id": body["id"], "result": result})).into_response()
            }
        }),
    );
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", socket.local_addr().unwrap());
    let url = format!("{origin}/mcp");
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    (url, origin, hits, rx)
}

fn drain_readonly_probe_exchange(rx: &mut tokio::sync::mpsc::UnboundedReceiver<String>) {
    for expected in [
        "initialize",
        "notifications/initialized",
        "tools/list",
        "tools/list",
    ] {
        assert_eq!(rx.try_recv().unwrap(), expected);
    }
    assert!(rx.try_recv().is_err());
}

fn save_http_server(w: &Workspace, id: &str, url: &str) {
    let server: McpServer = serde_json::from_value(
        json!({"id": id, "name": id, "server": {"type": "http", "url": url}, "apps": {}}),
    )
    .unwrap();
    w.db.save_mcp_server(&server).unwrap();
}

fn ticket_of(view: &Value) -> Uuid {
    Uuid::parse_str(view["token"].as_str().unwrap()).unwrap()
}

fn probe_on(
    ctx: &Workspace,
    host: &Host,
    server_id: &str,
    token: Uuid,
    explicit_consent: bool,
) -> Result<Value> {
    ctx.probe_catalog(
        host,
        main_focus(),
        Probe {
            server_id: server_id.into(),
            token,
            explicit_consent,
        },
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn catalog514_matrix_observations_require_fresh_schema_evidence() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let host = Host::default();
    let (url, _, hits, mut rx) = loopback_catalog_fixture().await;
    save_http_server(&w, "fixture", &url);
    let ticket = ticket_of(&w.catalog(&host, "fixture").unwrap());
    let view = probe_on(&w, &host, "fixture", ticket, true).unwrap();
    assert_eq!(view["state"], "verified");
    drain_readonly_probe_exchange(&mut rx);
    let mut doc = w.catalog_storage().unwrap();
    let original = doc.value.entries[0].report.clone();
    let mut observed = Vec::new();
    for (stale, failed, superseded) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (true, true, false),
        (true, false, true),
    ] {
        let row = &mut doc.value.entries[0];
        row.report = original.clone();
        row.drift = true;
        row.superseded = superseded;
        if stale {
            row.report.verified_at -= LIMITS.max_age_ms;
        }
        if failed {
            row.report.unknown_reason = Some(list::UnknownReason::Timeout);
            row.report.pagination_complete = false;
        }
        doc.stamp =
            Some(store::write(&w.catalogue_key(), doc.stamp, &doc.value, || w.active()).unwrap());
        let detail = w.catalog(&host, "fixture").unwrap();
        let matrix = w.catalog_drift().unwrap();
        let entry = matrix["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["serverId"] == "fixture")
            .unwrap();
        observed.push(json!([detail["state"], entry["state"]]));
    }
    assert_eq!(hits.load(Ordering::SeqCst), 4);
    assert_eq!(
        observed,
        vec![
            json!(["schema_changed", "changed"]),
            json!(["expired", "unknown"]),
            json!(["unknown", "unknown"]),
            json!(["unknown", "unknown"]),
            json!(["schema_changed", "changed"]),
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn catalog514_rejects_ambiguous_rows_and_does_not_call_unusable_evidence_expired() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let host = Host::default();
    let (url, _, hits, mut rx) = loopback_catalog_fixture().await;
    save_http_server(&w, "fixture", &url);
    let ticket = ticket_of(&w.catalog(&host, "fixture").unwrap());
    probe_on(&w, &host, "fixture", ticket, true).unwrap();
    drain_readonly_probe_exchange(&mut rx);
    let mut doc = w.catalog_storage().unwrap();
    let original = doc.value.entries[0].report.clone();
    let mut states = Vec::new();
    for when in [Some(0), Some(original.verified_at + 60_000), None] {
        let row = &mut doc.value.entries[0];
        row.report = original.clone();
        if let Some(at) = when {
            row.report.verified_at = at;
        } else {
            row.report.estimator_version = "unsupported".into();
        }
        doc.stamp =
            Some(store::write(&w.catalogue_key(), doc.stamp, &doc.value, || w.active()).unwrap());
        let detail = w.catalog(&host, "fixture").unwrap();
        assert!(detail["budget"]["single"].is_null());
        states.push(detail["state"].clone());
    }
    let approved = ticket_of(&w.catalog(&host, "fixture").unwrap());
    let duplicate = w.catalog_storage().unwrap().value.entries.pop().unwrap();
    doc.value.entries.push(duplicate);
    store::write(&w.catalogue_key(), doc.stamp, &doc.value, || w.active()).unwrap();
    let ambiguous = (
        w.catalog(&host, "fixture").is_err(),
        w.catalog_drift().is_err(),
    );
    // Corruption after issuing a one-use ticket must not start a request or
    // silently replace one of two incompatible observations.
    let before = w.catalog_storage().unwrap().stamp;
    let attempt = probe_on(&w, &host, "fixture", approved, true);
    assert!(attempt.is_err());
    assert_eq!(w.catalog_storage().unwrap().stamp, before);
    assert_eq!(hits.load(Ordering::SeqCst), 4);
    assert_eq!(
        (states, ambiguous),
        (vec![json!("unknown"); 3], (true, true))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn catalog514_context_requires_explicit_selection_and_rechecks_source() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let host = Host::default();
    let source = w.source().unwrap().unwrap().selection().revision;
    let (url, _, hits, mut rx) = loopback_catalog_fixture().await;
    save_http_server(&w, "fixture", &url);
    let ticket = ticket_of(&w.catalog(&host, "fixture").unwrap());
    let report = probe_on(&w, &host, "fixture", ticket, true).unwrap();
    drain_readonly_probe_exchange(&mut rx);
    assert!(!report.to_string().contains("private-fixture-marker"));
    let inspect = |ids: Value| {
        let mut input = json!({"promptText":"列出字段","sourceRevision":source,"excludedIds":[],"preferProject":[]});
        if !ids.is_null() {
            input["toolIds"] = ids;
        }
        w.inspect_context(serde_json::from_value(input).unwrap())
    };
    let plain = inspect(Value::Null).unwrap();
    assert_eq!(plain["toolTokens"], 0);
    assert!(plain.get("toolBudget").is_none());
    assert!(!plain.to_string().contains("private-fixture-marker"));
    let options = plain["availableTools"]
        .as_array()
        .expect("locally verified catalogue");
    assert_eq!(options.len(), 2);
    assert!(options
        .iter()
        .all(|t| t["schema"].is_null() && t["selected"] == false));
    let id = &options.iter().find(|t| t["toolName"] == "first").unwrap()["id"];
    let picked = inspect(json!([id])).unwrap();
    assert_ne!(plain["digest"], picked["digest"]);
    let selected = picked["availableTools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["selected"] == true)
        .unwrap();
    assert_eq!(&selected["id"], id);
    let schema = selected["schema"].as_str().unwrap();
    assert!(schema.contains("private-fixture-marker"));
    assert_eq!(picked["toolTokens"], schema.len());
    assert_eq!(
        picked["toolBudget"],
        json!({"estimatedTokens":schema.len(),"limit":LIMITS.project,"status":"within"})
    );
    assert!(!picked["blocked"].as_bool().unwrap());
    assert!(inspect(json!([id, id])).is_err());
    assert!(inspect(json!([Uuid::new_v4()])).is_err());
    let approval = serde_json::from_value(
        json!({"digest":picked["digest"],"toolIds":[id],"excludedIds":[],"preferProject":[]}),
    )
    .unwrap();
    // Untrusted descriptions must not become privileged model instructions.
    assert!(w
        .instructions("列出字段", &source, Some(&approval))
        .unwrap()
        .is_none());
    assert!(w
        .instructions("其他问题", &source, Some(&approval))
        .is_err());
    let mut server = w.db.get_mcp_server("fixture").unwrap().unwrap();
    server.server["headers"] = json!({"X-Test":"changed"});
    w.db.save_mcp_server(&server).unwrap();
    assert!(inspect(json!([id])).is_err());
    assert!(w
        .instructions("列出字段", &source, Some(&approval))
        .is_err());
    assert!(!inspect(Value::Null)
        .unwrap()
        .to_string()
        .contains("private-fixture-marker"));
    assert_eq!(hits.load(Ordering::SeqCst), 4);
}

fn live_at<'a>(
    current: &'a policy::Snapshot,
    now: i64,
    bans: &'a [policy::Ban<'a>],
) -> policy::Live<'a> {
    policy::Live {
        current,
        now,
        revoked: false,
        isolated: true,
        bans: Some(bans),
        active: Some(&[]),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn catalog514_team_bans_invalidate_prior_tickets_without_probe_or_side_effects() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let host = Host::default();
    let (fixture_url, fixture_origin, fixture_hits, mut fixture_rx) =
        loopback_catalog_fixture().await;
    let (peer_url, _peer_origin, peer_hits, mut peer_rx) = loopback_catalog_fixture().await;
    for (id, url) in [("fixture", &fixture_url), ("peer", &peer_url)] {
        save_http_server(&w, id, url);
    }
    let ticket = |ctx: &Workspace, id: &str| ticket_of(&ctx.catalog(&host, id).unwrap());
    let assert_no_side_effects =
        |expected_stamp: Option<Uuid>,
         expected_entries: usize,
         expected_fixture_hits: usize,
         expected_peer_hits: usize,
         fixture_rx: &mut tokio::sync::mpsc::UnboundedReceiver<String>,
         peer_rx: &mut tokio::sync::mpsc::UnboundedReceiver<String>| {
            assert_eq!(fixture_hits.load(Ordering::SeqCst), expected_fixture_hits);
            assert_eq!(peer_hits.load(Ordering::SeqCst), expected_peer_hits);
            assert!(fixture_rx.try_recv().is_err());
            assert!(peer_rx.try_recv().is_err());
            let stored = w.catalog_storage().unwrap();
            assert_eq!(stored.stamp, expected_stamp);
            assert_eq!(stored.value.entries.len(), expected_entries);
            for id in ["fixture", "peer"] {
                assert!(w
                    .db
                    .get_mcp_server(id)
                    .unwrap()
                    .unwrap()
                    .apps
                    .enabled_targets()
                    .is_empty());
            }
            assert!(!root.path().join(".claude.json").exists());
            assert!(!root.path().join(".codex/config.toml").exists());
        };

    let org = Uuid::new_v4();
    let expires = now() + 300_000;
    let install = |ctx: &Workspace, name: &str, generation: u64, revoked: bool, bans: Value| {
        install_team_package(
            ctx,
            &host,
            root.path(),
            name,
            &signed_team_package(4, org, generation, expires, revoked, bans),
        )
    };

    // 1. Source ban invalidates a pre-policy ticket even with explicit re-confirmation,
    //    blocks new tickets for the banned source, and leaves unrelated sources working.
    let pre_source_ticket = ticket(&w, "fixture");
    let gen1 = install(
        &w,
        "gen1-source-ban",
        1,
        false,
        json!([{"kind": "source", "target": "fixture", "tool": null}]),
    );
    assert_eq!(gen1["state"], "active");
    assert_eq!(gen1["generation"], 1);
    assert!(matches!(
        probe_on(&w, &host, "fixture", pre_source_ticket, true),
        Err(Stale)
    ));
    assert!(matches!(
        probe_on(&w, &host, "fixture", pre_source_ticket, true),
        Err(Stale)
    ));
    assert!(matches!(w.catalog(&host, "fixture"), Err(Unavailable)));
    assert_no_side_effects(None, 0, 0, 0, &mut fixture_rx, &mut peer_rx);

    let peer_token = ticket(&w, "peer");
    let peer_verified = probe_on(&w, &host, "peer", peer_token, true).unwrap();
    assert_eq!(peer_verified["state"], "verified");
    drain_readonly_probe_exchange(&mut peer_rx);
    let stamp_after_peer = w.catalog_storage().unwrap().stamp;
    assert!(stamp_after_peer.is_some());
    assert_no_side_effects(stamp_after_peer, 1, 0, 4, &mut fixture_rx, &mut peer_rx);

    // 2. Application ban ("fyagent") invalidates an outstanding ticket issued under gen 1.
    let pre_app_ban_ticket = ticket(&w, "peer");
    let gen2 = install(
        &w,
        "gen2-app-ban",
        2,
        false,
        json!([{"kind": "app", "target": "fyagent", "tool": null}]),
    );
    assert_eq!(gen2["generation"], 2);
    assert!(matches!(
        probe_on(&w, &host, "peer", pre_app_ban_ticket, true),
        Err(Stale)
    ));
    assert!(matches!(w.catalog(&host, "fixture"), Err(Unavailable)));
    assert!(matches!(w.catalog(&host, "peer"), Err(Unavailable)));
    assert_no_side_effects(stamp_after_peer, 1, 0, 4, &mut fixture_rx, &mut peer_rx);

    // 3. Unrelated bans (other app, other source, other external origin, other source's tool)
    //    block the targeted app ("codex") while permitting a fresh read-only catalog probe.
    let gen3 = install(
        &w,
        "gen3-unrelated-bans",
        3,
        false,
        json!([
            {"kind": "app", "target": "codex", "tool": null},
            {"kind": "source", "target": "unrelated-source", "tool": null},
            {"kind": "external", "target": "https://blocked.invalid", "tool": null},
            {"kind": "tool", "target": "unrelated-source", "tool": "first"}
        ]),
    );
    assert_eq!(gen3["generation"], 3);
    assert!(w.source().unwrap().is_none());
    let fixture_token = ticket(&w, "fixture");
    let fixture_verified = probe_on(&w, &host, "fixture", fixture_token, true).unwrap();
    assert_eq!(fixture_verified["state"], "verified");
    drain_readonly_probe_exchange(&mut fixture_rx);
    let stamp_after_fixture = w.catalog_storage().unwrap().stamp;
    assert_ne!(stamp_after_fixture, stamp_after_peer);
    assert_no_side_effects(stamp_after_fixture, 2, 4, 4, &mut fixture_rx, &mut peer_rx);

    // 4. Targeted external origin ban invalidates pre-update tickets for both servers,
    //    denies new tickets for the banned origin, and still allows a fresh ticket on peer.
    let pre_ext_fixture = ticket(&w, "fixture");
    let pre_ext_peer = ticket(&w, "peer");
    let gen4 = install(
        &w,
        "gen4-targeted-external-ban",
        4,
        false,
        json!([{"kind": "external", "target": fixture_origin, "tool": null}]),
    );
    assert_eq!(gen4["generation"], 4);
    assert!(matches!(
        probe_on(&w, &host, "fixture", pre_ext_fixture, true),
        Err(Stale)
    ));
    assert!(matches!(
        probe_on(&w, &host, "peer", pre_ext_peer, true),
        Err(Stale)
    ));
    assert_no_side_effects(stamp_after_fixture, 2, 4, 4, &mut fixture_rx, &mut peer_rx);
    assert!(matches!(w.catalog(&host, "fixture"), Err(Unavailable)));

    let fresh_peer = ticket(&w, "peer");
    assert_eq!(
        probe_on(&w, &host, "peer", fresh_peer, true).unwrap()["state"],
        "verified"
    );
    drain_readonly_probe_exchange(&mut peer_rx);
    let stamp_after_peer_reprobe = w.catalog_storage().unwrap().stamp;
    assert_no_side_effects(
        stamp_after_peer_reprobe,
        2,
        4,
        8,
        &mut fixture_rx,
        &mut peer_rx,
    );

    // 5. Project switch rotates scope against old tickets; blanket external and global "all"
    //    bans each invalidate live pre-update tickets across projects without probe side effects.
    let pre_switch_peer = ticket(&w, "peer");
    let proj_view = w
        .project(projects::Read {
            project_id: Some(w.id),
        })
        .unwrap();
    let revision = proj_view["current"]["revision"]
        .as_str()
        .unwrap()
        .to_owned();
    w.create(projects::Create {
        name: "项目 B".into(),
        request_id: Uuid::new_v4(),
        scope: w.scope,
        revision,
    })
    .unwrap();
    let project_b = Workspace::open(w.db.clone()).unwrap();
    assert_ne!(project_b.id, w.id);
    assert!(matches!(
        probe_on(&project_b, &host, "peer", pre_switch_peer, true),
        Err(Stale)
    ));
    assert_no_side_effects(
        stamp_after_peer_reprobe,
        2,
        4,
        8,
        &mut fixture_rx,
        &mut peer_rx,
    );

    let b_pre_blanket = ticket(&project_b, "peer");
    let gen5 = install(
        &project_b,
        "gen5-blanket-external-ban",
        5,
        false,
        json!([{"kind": "external", "target": null, "tool": null}]),
    );
    assert_eq!(gen5["generation"], 5);
    assert!(matches!(
        probe_on(&project_b, &host, "peer", b_pre_blanket, true),
        Err(Stale)
    ));
    assert!(matches!(
        project_b.catalog(&host, "fixture"),
        Err(Unavailable)
    ));
    assert!(matches!(project_b.catalog(&host, "peer"), Err(Unavailable)));
    assert_no_side_effects(
        stamp_after_peer_reprobe,
        2,
        4,
        8,
        &mut fixture_rx,
        &mut peer_rx,
    );

    let gen6 = install(&project_b, "gen6-clear-before-all", 6, false, json!([]));
    assert_eq!(gen6["state"], "active");
    assert_eq!(gen6["generation"], 6);
    let b_peer_before_all =
        probe_on(&project_b, &host, "peer", ticket(&project_b, "peer"), true).unwrap();
    assert_eq!(b_peer_before_all["state"], "verified");
    drain_readonly_probe_exchange(&mut peer_rx);
    let stamp_after_b_peer = w.catalog_storage().unwrap().stamp;
    assert_ne!(stamp_after_b_peer, stamp_after_peer_reprobe);
    assert_no_side_effects(stamp_after_b_peer, 3, 4, 12, &mut fixture_rx, &mut peer_rx);
    let b_pre_all_peer = ticket_of(&b_peer_before_all);
    let b_pre_all_fixture = ticket(&project_b, "fixture");

    let gen7 = install(
        &project_b,
        "gen7-all-ban",
        7,
        false,
        json!([{"kind": "all", "target": null, "tool": null}]),
    );
    assert_eq!(gen7["state"], "active");
    assert_eq!(gen7["generation"], 7);
    assert!(matches!(
        probe_on(&project_b, &host, "fixture", b_pre_all_fixture, true),
        Err(Stale)
    ));
    assert!(matches!(
        probe_on(&project_b, &host, "peer", b_pre_all_peer, true),
        Err(Stale)
    ));
    assert!(matches!(
        project_b.catalog(&host, "fixture"),
        Err(Unavailable)
    ));
    assert!(matches!(project_b.catalog(&host, "peer"), Err(Unavailable)));
    assert_no_side_effects(stamp_after_b_peer, 3, 4, 12, &mut fixture_rx, &mut peer_rx);

    // 6. Signed revocation invalidates live pre-update tickets without probe or business
    //    side effects, while retiring the team lease.
    let gen8 = install(&project_b, "gen8-clear-before-revoke", 8, false, json!([]));
    assert_eq!(gen8["state"], "active");
    assert_eq!(gen8["generation"], 8);
    let b_fixture_before_revoke = probe_on(
        &project_b,
        &host,
        "fixture",
        ticket(&project_b, "fixture"),
        true,
    )
    .unwrap();
    assert_eq!(b_fixture_before_revoke["state"], "verified");
    drain_readonly_probe_exchange(&mut fixture_rx);
    let stamp_after_b_fixture = w.catalog_storage().unwrap().stamp;
    assert_ne!(stamp_after_b_fixture, stamp_after_b_peer);
    assert_no_side_effects(
        stamp_after_b_fixture,
        4,
        8,
        12,
        &mut fixture_rx,
        &mut peer_rx,
    );
    let b_pre_revoke_fixture = ticket_of(&b_fixture_before_revoke);
    let b_pre_revoke_peer = ticket(&project_b, "peer");

    let gen9 = install(&project_b, "gen9-signed-revoke", 9, true, json!([]));
    assert_eq!(gen9["state"], "revoked");
    assert_eq!(gen9["generation"], 9);
    assert_eq!(gen9["rules"], json!([]));
    assert_eq!(gen9["bans"], json!([]));
    assert_eq!(project_b.read_team().unwrap()["state"], "revoked");
    assert!(project_b.team_policy().unwrap().lease().is_none());
    assert!(matches!(
        probe_on(&project_b, &host, "fixture", b_pre_revoke_fixture, true),
        Err(Stale)
    ));
    assert!(matches!(
        probe_on(&project_b, &host, "peer", b_pre_revoke_peer, true),
        Err(Stale)
    ));
    assert!(project_b.catalog(&host, "peer").unwrap()["token"].is_string());
    assert_no_side_effects(
        stamp_after_b_fixture,
        4,
        8,
        12,
        &mut fixture_rx,
        &mut peer_rx,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn catalog514_tool_only_ban_allows_readonly_connect_without_granting_tool_execution() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let host = Host::default();
    let (url, origin, hits, mut rx) = loopback_catalog_fixture().await;
    save_http_server(&w, "fixture", &url);

    let org = Uuid::new_v4();
    let expires = now() + 300_000;
    let install = |name: &str, generation: u64, bans: Value| {
        install_team_package(
            &w,
            &host,
            root.path(),
            name,
            &signed_team_package(8, org, generation, expires, false, bans),
        )
    };
    let applied = install(
        "tool-only-ban-gen1",
        1,
        json!([{"kind": "tool", "target": "fixture", "tool": "first"}]),
    );
    assert_eq!(applied["state"], "active");

    let view = w.catalog(&host, "fixture").unwrap();
    assert_eq!(view["state"], "unverified");
    let token = ticket_of(&view);
    assert!(probe_on(&w, &host, "fixture", token, false).is_err());
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    let verified = probe_on(&w, &host, "fixture", token, true).unwrap();
    assert_eq!(verified["state"], "verified");
    assert_eq!(verified["report"]["toolCount"], 2);
    assert_eq!(
        verified["budget"]["single"],
        verified["report"]["estimatedTokens"]
    );
    assert!(!verified.to_string().contains("private-fixture-marker"));
    assert_eq!(hits.load(Ordering::SeqCst), 4);
    drain_readonly_probe_exchange(&mut rx);
    assert!(matches!(
        probe_on(&w, &host, "fixture", token, true),
        Err(Stale)
    ));
    assert_eq!(hits.load(Ordering::SeqCst), 4);
    let saved = w.db.get_mcp_server("fixture").unwrap().unwrap();
    assert!(saved.apps.enabled_targets().is_empty());

    // Reconstruct the live team bans and verify Connect never authorizes LoadSchema or Execute
    // for either the banned tool ("first") or the unbanned sibling tool ("second").
    let team = w.team_policy().unwrap();
    let listed = w.task_tools(&[], team.stamp).unwrap();
    assert_eq!(listed.options.len(), 1);
    assert_eq!(listed.options[0]["toolName"], "second");
    let stored =
        serde_json::to_value(&w.catalog_storage().unwrap().value.entries[0].descriptions).unwrap();
    assert_eq!(stored["tools"][0]["name"], "first");
    let first_id = Uuid::parse_str(stored["tools"][0]["id"].as_str().unwrap()).unwrap();
    assert!(matches!(w.task_tools(&[first_id], team.stamp), Err(Stale)));
    let bans = team.catalog_bans(&origin);
    let now_ms = chrono::Utc::now().timestamp_millis();
    let until = now_ms + 60_000;
    let connect_snap = snapshot(&w, &saved, until);
    let connect_grant = policy::approve(
        Some(policy::Confirmation {
            id: "catalog-connect",
            reviewed: &connect_snap,
        }),
        None,
        &live_at(&connect_snap, now_ms, &bans),
    )
    .unwrap();
    assert_eq!(
        policy::check(Some(&connect_grant), &live_at(&connect_snap, now_ms, &bans)),
        Ok(())
    );

    let schema_digest = verified["report"]["schemaDigest"]
        .as_str()
        .unwrap()
        .to_owned();
    let facts = policy::Facts {
        kind: policy::Kind::Mcp,
        lock: policy::CapabilityLock {
            version: "1".into(),
            artifact_hash: list::source_digest(&saved),
            schema_hash: schema_digest,
        },
        effects: policy::Effects {
            untrusted_input: false,
            sensitive_read: false,
            disk_write: false,
            network_send: false,
        },
    };
    let tool_snap = |operation: policy::Operation| policy::Snapshot {
        operation,
        facts: Some(facts.clone()),
        ..connect_snap.clone()
    };

    let load_first = tool_snap(policy::Operation::LoadSchema("first".into()));
    let exec_first = tool_snap(policy::Operation::Execute("first".into()));
    let load_second = tool_snap(policy::Operation::LoadSchema("second".into()));
    let exec_second = tool_snap(policy::Operation::Execute("second".into()));

    // Connect grant cannot be reused for any tool schema load or tool execution.
    for blocked_by_ban in [&load_first, &exec_first] {
        assert_eq!(
            policy::check(
                Some(&connect_grant),
                &live_at(blocked_by_ban, now_ms, &bans)
            ),
            Err(policy::Denied::TeamBan)
        );
        assert!(matches!(
            policy::approve(
                Some(policy::Confirmation {
                    id: "explicit-tool-confirm",
                    reviewed: blocked_by_ban,
                }),
                None,
                &live_at(blocked_by_ban, now_ms, &bans),
            ),
            Err(policy::Denied::TeamBan)
        ));
    }
    for unbanned_tool_op in [&load_second, &exec_second] {
        assert_eq!(
            policy::check(
                Some(&connect_grant),
                &live_at(unbanned_tool_op, now_ms, &bans)
            ),
            Err(policy::Denied::WrongScope)
        );
        assert!(matches!(
            policy::approve(None, None, &live_at(unbanned_tool_op, now_ms, &bans)),
            Err(policy::Denied::Unapproved)
        ));
    }

    // Even a pre-existing tool execution grant for "first" fails closed on recheck under team ban.
    let prior_first_grant = policy::approve(
        Some(policy::Confirmation {
            id: "pre-policy-first",
            reviewed: &exec_first,
        }),
        None,
        &live_at(&exec_first, now_ms, &[]),
    )
    .unwrap();
    assert_eq!(
        policy::check(
            Some(&prior_first_grant),
            &live_at(&exec_first, now_ms, &bans)
        ),
        Err(policy::Denied::TeamBan)
    );

    // An independent explicit confirmation for the unbanned tool "second" succeeds in gen 1,
    // then immediately fails closed once gen 2 expands the tool ban to "second" as well.
    let second_grant = policy::approve(
        Some(policy::Confirmation {
            id: "explicit-second-exec",
            reviewed: &exec_second,
        }),
        None,
        &live_at(&exec_second, now_ms, &bans),
    )
    .unwrap();
    assert_eq!(
        policy::check(Some(&second_grant), &live_at(&exec_second, now_ms, &bans)),
        Ok(())
    );

    let pre_gen2_ticket = ticket_of(&w.catalog(&host, "fixture").unwrap());
    install(
        "tool-only-ban-gen2",
        2,
        json!([
            {"kind": "tool", "target": "fixture", "tool": "first"},
            {"kind": "tool", "target": "fixture", "tool": "second"}
        ]),
    );
    assert!(matches!(
        probe_on(&w, &host, "fixture", pre_gen2_ticket, true),
        Err(Stale)
    ));
    assert_eq!(hits.load(Ordering::SeqCst), 4);

    let gen2_ticket = ticket_of(&w.catalog(&host, "fixture").unwrap());
    let refreshed = probe_on(&w, &host, "fixture", gen2_ticket, true).unwrap();
    assert_eq!(refreshed["state"], "verified");
    assert_eq!(hits.load(Ordering::SeqCst), 8);
    drain_readonly_probe_exchange(&mut rx);

    let team2 = w.team_policy().unwrap();
    let bans2 = team2.catalog_bans(&origin);
    assert_eq!(
        policy::check(Some(&second_grant), &live_at(&exec_second, now_ms, &bans2)),
        Err(policy::Denied::TeamBan)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn catalog514_only_reviewed_descriptions_reach_user_input_without_tool_permissions() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let (model, mut seen) = super::super::tests::server().await;
    let w = workspace(&model);
    let source = w.source().unwrap().unwrap().selection().revision;
    let host = Host::default();
    let (url, _, hits, mut rx) = loopback_catalog_fixture().await;
    save_http_server(&w, "fixture", &url);
    let probe = || {
        let ticket = ticket_of(&w.catalog(&host, "fixture").unwrap());
        probe_on(&w, &host, "fixture", ticket, true).unwrap();
    };
    probe();
    drain_readonly_probe_exchange(&mut rx);
    let inspect = |ids: Value| {
        w.inspect_context(serde_json::from_value(json!({
        "promptText":"列出字段","sourceRevision":source,"excludedIds":[],"preferProject":[],"toolIds":ids
    })).unwrap()).unwrap()
    };
    let submit = |context| {
        w.submit(
            main_focus(),
            Submission {
                request_id: Uuid::new_v4(),
                prompt_text: "列出字段".into(),
                source_revision: source.clone(),
                explicit_user_dispatch: true,
                context,
                interactive_at_ms: now(),
                environment: delivery::Environment::Ready,
            },
        )
    };
    let plain = inspect(json!([]));
    assert!(submit(None).is_ok());
    let body = seen.try_recv().unwrap();
    assert_eq!(body["input"], "列出字段");
    assert!(!body.to_string().contains("private-fixture-marker"));
    let first = &plain["availableTools"][0]["id"];
    let picked = inspect(json!([first]));
    let schema = picked["availableTools"][0]["schema"].as_str().unwrap();
    let approval = || {
        serde_json::from_value(json!({
            "digest":picked["digest"],"toolIds":[first],"excludedIds":[],"preferProject":[]
        }))
        .unwrap()
    };
    assert!(submit(Some(approval())).is_ok());
    let body = seen.try_recv().unwrap();
    assert_eq!(body["input"][0]["role"], "user");
    let content = &body["input"][0]["content"];
    assert_eq!(content[0]["type"], "input_text");
    assert!(content[0]["text"].as_str().unwrap().contains(schema));
    assert_eq!(content[1], json!({"type":"input_text","text":"列出字段"}));
    assert!(!body.to_string().contains("second"));
    assert!(!body.to_string().contains(&url));
    for field in [
        "instructions",
        "tools",
        "tool_choice",
        "parallel_tool_calls",
    ] {
        assert!(body.get(field).is_none());
    }
    assert_eq!(hits.load(Ordering::SeqCst), 4);
    // Even an identical new probe represents a different review.
    probe();
    drain_readonly_probe_exchange(&mut rx);
    assert!(submit(Some(approval())).is_err());
    assert!(seen.try_recv().is_err());
    assert_eq!(hits.load(Ordering::SeqCst), 8);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn catalog514_selection_invalidates_across_project_ttl_change_and_supersede() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let host = Host::default();
    let (url, _, hits, mut rx) = loopback_catalog_fixture().await;
    save_http_server(&w, "fixture", &url);
    let ticket = ticket_of(&w.catalog(&host, "fixture").unwrap());
    let checked = probe_on(&w, &host, "fixture", ticket, true).unwrap();
    assert_eq!(checked["state"], "verified");
    drain_readonly_probe_exchange(&mut rx);
    let rev_of = |ctx: &Workspace| ctx.source().unwrap().unwrap().selection().revision;
    let inspect = |ctx: &Workspace, ids: Value| {
        let raw = json!({
            "promptText": "列出字段", "sourceRevision": rev_of(ctx),
            "excludedIds": [], "preferProject": [], "toolIds": ids
        });
        ctx.inspect_context(serde_json::from_value(raw).unwrap())
    };
    let stamp = w.team_policy().unwrap().stamp;
    let initial = w.task_tools(&[], stamp).unwrap();
    assert_eq!(initial.options.len(), 2);
    let old_id = Uuid::parse_str(initial.options[0]["id"].as_str().unwrap()).unwrap();
    let picked = inspect(&w, json!([old_id])).unwrap();
    let approval = serde_json::from_value(
        json!({"digest":picked["digest"],"toolIds":[old_id],"excludedIds":[],"preferProject":[]}),
    )
    .unwrap();
    let approved_input = w
        .task_input("列出字段", &rev_of(&w), Some(&approval))
        .unwrap();
    assert_eq!(approved_input.schemas.len(), 1);
    let mut assert_invalidated = |ctx: &Workspace| {
        let s = ctx.team_policy().unwrap().stamp;
        assert!(ctx.task_tools(&[], s).unwrap().options.is_empty());
        let plain = inspect(ctx, json!([])).unwrap();
        assert_eq!(
            (&plain["availableTools"], &plain["toolTokens"]),
            (&json!([]), &json!(0))
        );
        assert!(matches!(ctx.task_tools(&[old_id], s), Err(Stale)));
        assert!(matches!(inspect(ctx, json!([old_id])), Err(Stale)));
        assert!(matches!(
            ctx.task_input("列出字段", &rev_of(ctx), Some(&approval)),
            Err(Stale)
        ));
        assert_eq!(hits.load(Ordering::SeqCst), 4);
        assert!(rx.try_recv().is_err());
    };
    let mut doc = w.catalog_storage().unwrap();
    let base = doc.value.entries[0].report.clone();
    for (age, drift, superseded) in [
        (LIMITS.max_age_ms, false, false),
        (0, true, false),
        (0, false, true),
    ] {
        let row = &mut doc.value.entries[0];
        row.report = base.clone();
        row.report.verified_at -= age;
        row.drift = drift;
        row.superseded = superseded;
        doc.stamp =
            Some(store::write(&w.catalogue_key(), doc.stamp, &doc.value, || w.active()).unwrap());
        assert_invalidated(&w);
    }
    doc.value.entries[0].superseded = false;
    store::write(&w.catalogue_key(), doc.stamp, &doc.value, || w.active()).unwrap();
    assert_eq!(w.task_tools(&[old_id], stamp).unwrap().options.len(), 2);
    save_http_server(&w, "fixture", "http://127.0.0.1:9/mcp");
    assert_invalidated(&w);
    save_http_server(&w, "fixture", &url);
    assert_eq!(w.task_tools(&[old_id], stamp).unwrap().options.len(), 2);
    let proj = w
        .project(projects::Read {
            project_id: Some(w.id),
        })
        .unwrap();
    let rev = proj["current"]["revision"].as_str().unwrap().to_owned();
    w.create(projects::Create {
        name: "项目 B".into(),
        request_id: Uuid::new_v4(),
        scope: w.scope,
        revision: rev,
    })
    .unwrap();
    let project_b = Workspace::open(w.db.clone()).unwrap();
    assert_ne!(project_b.id, w.id);
    assert_invalidated(&project_b);
    assert!(matches!(w.task_tools(&[], stamp), Err(Stale)));
    assert!(matches!(inspect(&w, json!([old_id])), Err(Stale)));
    assert!(matches!(
        w.task_input("列出字段", &rev_of(&w), Some(&approval)),
        Err(Stale)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn catalog514_model_function_call_reply_is_rejected_without_tool_execution_or_retry() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let model_hits = Arc::new(AtomicUsize::new(0));
    let counter = model_hits.clone();
    let (tx, mut seen) = tokio::sync::mpsc::unbounded_channel();
    let app = Router::new().route(
        "/v1/responses",
        post(move |headers: HeaderMap, Json(body): Json<Value>| {
            let (tx, counter) = (tx.clone(), counter.clone());
            async move {
                assert_eq!(headers["authorization"], "Bearer fixture-only-plain-primary");
                counter.fetch_add(1, Ordering::SeqCst);
                tx.send(body).unwrap();
                Json(json!({
                    "object": "response", "id": "fixture", "model": "text-model", "status": "completed",
                    "output": [
                        {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "先查一下"}]},
                        {"type": "function_call", "call_id": "call_1", "name": "first", "arguments": "{}"}
                    ]
                }))
                .into_response()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let model_url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let ctx = workspace(&model_url);
    let source = ctx.source().unwrap().unwrap().selection().revision;
    let host = Host::default();
    let focus = main_focus();
    let (mcp_url, _, mcp_hits, mut mcp_rx) = loopback_catalog_fixture().await;
    save_http_server(&ctx, "fixture", &mcp_url);
    let ticket = ticket_of(&ctx.catalog(&host, "fixture").unwrap());
    assert_eq!(
        probe_on(&ctx, &host, "fixture", ticket, true).unwrap()["state"],
        "verified"
    );
    drain_readonly_probe_exchange(&mut mcp_rx);
    let deadline = || std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut take_only_post = |expected_posts: usize| -> Value {
        let body = seen.try_recv().unwrap();
        assert!(seen.try_recv().is_err());
        assert_eq!(model_hits.load(Ordering::SeqCst), expected_posts);
        assert_eq!(mcp_hits.load(Ordering::SeqCst), 4);
        assert!(mcp_rx.try_recv().is_err());
        for field in [
            "instructions",
            "tools",
            "tool_choice",
            "parallel_tool_calls",
            "functions",
            "function_call",
        ] {
            assert!(body.get(field).is_none());
        }
        body
    };
    assert!(matches!(
        ctx.call(&focus, &source, "列出字段", false, None, deadline())
            .await,
        Err(InvalidResult)
    ));
    let body = take_only_post(1);
    assert_eq!(body["input"], "列出字段");
    assert!(!body.to_string().contains("private-fixture-marker"));
    let inspect = |ids: Value| {
        ctx.inspect_context(
            serde_json::from_value(json!({
                "promptText": "列出字段", "sourceRevision": source,
                "excludedIds": [], "preferProject": [], "toolIds": ids
            }))
            .unwrap(),
        )
        .unwrap()
    };
    let plain = inspect(json!([]));
    assert_eq!(plain["availableTools"][0]["toolName"], "first");
    let first = &plain["availableTools"][0]["id"];
    let picked = inspect(json!([first]));
    let schema = picked["availableTools"][0]["schema"].as_str().unwrap();
    let approval = serde_json::from_value(json!({
        "digest": picked["digest"], "toolIds": [first], "excludedIds": [], "preferProject": []
    }))
    .unwrap();
    assert!(matches!(
        ctx.call(
            &focus,
            &source,
            "列出字段",
            false,
            Some(&approval),
            deadline()
        )
        .await,
        Err(InvalidResult)
    ));
    let body = take_only_post(2);
    assert_eq!(body["input"][0]["role"], "user");
    let content = &body["input"][0]["content"];
    assert_eq!(content[0]["type"], "input_text");
    assert!(content[0]["text"].as_str().unwrap().contains(schema));
    assert_eq!(
        content[1],
        json!({"type": "input_text", "text": "列出字段"})
    );
    assert!(!body.to_string().contains("second") && !body.to_string().contains(&mcp_url));
}
