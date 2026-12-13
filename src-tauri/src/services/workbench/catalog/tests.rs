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
        let server: McpServer = serde_json::from_value(
            json!({"id": id, "name": id, "server": {"type": "http", "url": url}, "apps": {}}),
        )
        .unwrap();
        w.db.save_mcp_server(&server).unwrap();
    }
    let ticket_of = |view: &Value| Uuid::parse_str(view["token"].as_str().unwrap()).unwrap();
    let probe_on = |ctx: &Workspace, server_id: &str, token: Uuid, explicit_consent: bool| {
        ctx.probe_catalog(
            &host,
            main_focus(),
            Probe {
                server_id: server_id.into(),
                token,
                explicit_consent,
            },
        )
    };
    let assert_no_side_effects = |expected_stamp: Option<Uuid>, expected_entries: usize| {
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

    // 1. Source ban invalidates a pre-policy ticket even with explicit re-confirmation,
    //    blocks new tickets for the banned source, and leaves unrelated sources working.
    let pre_source_ticket = ticket_of(&w.catalog(&host, "fixture").unwrap());
    let gen1 = install_team_package(
        &w,
        &host,
        root.path(),
        "gen1-source-ban",
        &signed_team_package(
            4,
            org,
            1,
            expires,
            false,
            json!([{"kind": "source", "target": "fixture", "tool": null}]),
        ),
    );
    assert_eq!(gen1["state"], "active");
    assert_eq!(gen1["generation"], 1);
    assert!(matches!(
        probe_on(&w, "fixture", pre_source_ticket, true),
        Err(Stale)
    ));
    assert!(matches!(
        probe_on(&w, "fixture", pre_source_ticket, true),
        Err(Stale)
    ));
    assert!(matches!(w.catalog(&host, "fixture"), Err(Unavailable)));
    assert_eq!(fixture_hits.load(Ordering::SeqCst), 0);
    assert!(fixture_rx.try_recv().is_err());
    assert_no_side_effects(None, 0);

    let peer_token = ticket_of(&w.catalog(&host, "peer").unwrap());
    let peer_verified = probe_on(&w, "peer", peer_token, true).unwrap();
    assert_eq!(peer_verified["state"], "verified");
    assert_eq!(peer_hits.load(Ordering::SeqCst), 4);
    drain_readonly_probe_exchange(&mut peer_rx);
    let stamp_after_peer = w.catalog_storage().unwrap().stamp;
    assert!(stamp_after_peer.is_some());
    assert_no_side_effects(stamp_after_peer, 1);

    // 2. Application ban ("fyagent") invalidates an outstanding ticket issued under gen 1.
    let pre_app_ban_ticket = ticket_of(&w.catalog(&host, "peer").unwrap());
    let gen2 = install_team_package(
        &w,
        &host,
        root.path(),
        "gen2-app-ban",
        &signed_team_package(
            4,
            org,
            2,
            expires,
            false,
            json!([{"kind": "app", "target": "fyagent", "tool": null}]),
        ),
    );
    assert_eq!(gen2["generation"], 2);
    assert!(matches!(
        probe_on(&w, "peer", pre_app_ban_ticket, true),
        Err(Stale)
    ));
    assert!(matches!(w.catalog(&host, "fixture"), Err(Unavailable)));
    assert!(matches!(w.catalog(&host, "peer"), Err(Unavailable)));
    assert_eq!(fixture_hits.load(Ordering::SeqCst), 0);
    assert_eq!(peer_hits.load(Ordering::SeqCst), 4);
    assert!(peer_rx.try_recv().is_err());
    assert_no_side_effects(stamp_after_peer, 1);

    // 3. Unrelated bans (other app, other source, other external origin, other source's tool)
    //    block the targeted app ("codex") while permitting a fresh read-only catalog probe.
    let gen3 = install_team_package(
        &w,
        &host,
        root.path(),
        "gen3-unrelated-bans",
        &signed_team_package(
            4,
            org,
            3,
            expires,
            false,
            json!([
                {"kind": "app", "target": "codex", "tool": null},
                {"kind": "source", "target": "unrelated-source", "tool": null},
                {"kind": "external", "target": "https://blocked.invalid", "tool": null},
                {"kind": "tool", "target": "unrelated-source", "tool": "first"}
            ]),
        ),
    );
    assert_eq!(gen3["generation"], 3);
    assert!(w.source().unwrap().is_none());
    let fixture_token = ticket_of(&w.catalog(&host, "fixture").unwrap());
    let fixture_verified = probe_on(&w, "fixture", fixture_token, true).unwrap();
    assert_eq!(fixture_verified["state"], "verified");
    assert_eq!(fixture_hits.load(Ordering::SeqCst), 4);
    drain_readonly_probe_exchange(&mut fixture_rx);
    let stamp_after_fixture = w.catalog_storage().unwrap().stamp;
    assert_ne!(stamp_after_fixture, stamp_after_peer);
    assert_no_side_effects(stamp_after_fixture, 2);

    // 4. Targeted external origin ban invalidates pre-update tickets for both servers,
    //    denies new tickets for the banned origin, and still allows a fresh ticket on peer.
    let pre_ext_fixture = ticket_of(&w.catalog(&host, "fixture").unwrap());
    let pre_ext_peer = ticket_of(&w.catalog(&host, "peer").unwrap());
    let gen4 = install_team_package(
        &w,
        &host,
        root.path(),
        "gen4-targeted-external-ban",
        &signed_team_package(
            4,
            org,
            4,
            expires,
            false,
            json!([{"kind": "external", "target": fixture_origin, "tool": null}]),
        ),
    );
    assert_eq!(gen4["generation"], 4);
    assert!(matches!(
        probe_on(&w, "fixture", pre_ext_fixture, true),
        Err(Stale)
    ));
    assert!(matches!(
        probe_on(&w, "peer", pre_ext_peer, true),
        Err(Stale)
    ));
    assert_eq!(fixture_hits.load(Ordering::SeqCst), 4);
    assert_eq!(peer_hits.load(Ordering::SeqCst), 4);
    assert_no_side_effects(stamp_after_fixture, 2);
    assert!(matches!(w.catalog(&host, "fixture"), Err(Unavailable)));

    let fresh_peer = ticket_of(&w.catalog(&host, "peer").unwrap());
    assert_eq!(
        probe_on(&w, "peer", fresh_peer, true).unwrap()["state"],
        "verified"
    );
    assert_eq!(peer_hits.load(Ordering::SeqCst), 8);
    drain_readonly_probe_exchange(&mut peer_rx);
    let stamp_after_peer_reprobe = w.catalog_storage().unwrap().stamp;
    assert_no_side_effects(stamp_after_peer_reprobe, 2);

    // 5. Project switch rotates scope against old tickets; blanket external and global "all"
    //    bans invalidate outstanding tickets across projects without touching loopback endpoints.
    let pre_switch_peer = ticket_of(&w.catalog(&host, "peer").unwrap());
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
        probe_on(&project_b, "peer", pre_switch_peer, true),
        Err(Stale)
    ));
    assert_eq!(peer_hits.load(Ordering::SeqCst), 8);

    let b_pre_blanket = ticket_of(&project_b.catalog(&host, "peer").unwrap());
    let gen5 = install_team_package(
        &project_b,
        &host,
        root.path(),
        "gen5-blanket-external-ban",
        &signed_team_package(
            4,
            org,
            5,
            expires,
            false,
            json!([{"kind": "external", "target": null, "tool": null}]),
        ),
    );
    assert_eq!(gen5["generation"], 5);
    assert!(matches!(
        probe_on(&project_b, "peer", b_pre_blanket, true),
        Err(Stale)
    ));
    assert!(matches!(
        project_b.catalog(&host, "fixture"),
        Err(Unavailable)
    ));
    assert!(matches!(project_b.catalog(&host, "peer"), Err(Unavailable)));

    let gen6 = install_team_package(
        &project_b,
        &host,
        root.path(),
        "gen6-all-ban",
        &signed_team_package(
            4,
            org,
            6,
            expires,
            false,
            json!([{"kind": "all", "target": null, "tool": null}]),
        ),
    );
    assert_eq!(gen6["generation"], 6);
    assert!(matches!(
        project_b.catalog(&host, "fixture"),
        Err(Unavailable)
    ));
    assert!(matches!(project_b.catalog(&host, "peer"), Err(Unavailable)));
    assert_eq!(fixture_hits.load(Ordering::SeqCst), 4);
    assert_eq!(peer_hits.load(Ordering::SeqCst), 8);
    assert!(fixture_rx.try_recv().is_err());
    assert!(peer_rx.try_recv().is_err());
    assert_no_side_effects(stamp_after_peer_reprobe, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn catalog514_tool_only_ban_allows_readonly_connect_without_granting_tool_execution() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let host = Host::default();
    let (url, origin, hits, mut rx) = loopback_catalog_fixture().await;
    let server: McpServer = serde_json::from_value(
        json!({"id": "fixture", "name": "fixture", "server": {"type": "http", "url": url}, "apps": {}}),
    )
    .unwrap();
    w.db.save_mcp_server(&server).unwrap();

    let org = Uuid::new_v4();
    let expires = now() + 300_000;
    let applied = install_team_package(
        &w,
        &host,
        root.path(),
        "tool-only-ban-gen1",
        &signed_team_package(
            8,
            org,
            1,
            expires,
            false,
            json!([{"kind": "tool", "target": "fixture", "tool": "first"}]),
        ),
    );
    assert_eq!(applied["state"], "active");

    let view = w.catalog(&host, "fixture").unwrap();
    assert_eq!(view["state"], "unverified");
    let token = Uuid::parse_str(view["token"].as_str().unwrap()).unwrap();
    assert!(w
        .probe_catalog(
            &host,
            main_focus(),
            Probe {
                server_id: "fixture".into(),
                token,
                explicit_consent: false,
            },
        )
        .is_err());
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    let verified = w
        .probe_catalog(
            &host,
            main_focus(),
            Probe {
                server_id: "fixture".into(),
                token,
                explicit_consent: true,
            },
        )
        .unwrap();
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
        w.probe_catalog(
            &host,
            main_focus(),
            Probe {
                server_id: "fixture".into(),
                token,
                explicit_consent: true,
            },
        ),
        Err(Stale)
    ));
    assert_eq!(hits.load(Ordering::SeqCst), 4);
    let saved = w.db.get_mcp_server("fixture").unwrap().unwrap();
    assert!(saved.apps.enabled_targets().is_empty());

    // Reconstruct the live team bans and verify Connect never authorizes LoadSchema or Execute
    // for either the banned tool ("first") or the unbanned sibling tool ("second").
    let team = w.team_policy().unwrap();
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

    let pre_gen2_ticket = Uuid::parse_str(
        w.catalog(&host, "fixture").unwrap()["token"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    install_team_package(
        &w,
        &host,
        root.path(),
        "tool-only-ban-gen2",
        &signed_team_package(
            8,
            org,
            2,
            expires,
            false,
            json!([
                {"kind": "tool", "target": "fixture", "tool": "first"},
                {"kind": "tool", "target": "fixture", "tool": "second"}
            ]),
        ),
    );
    assert!(matches!(
        w.probe_catalog(
            &host,
            main_focus(),
            Probe {
                server_id: "fixture".into(),
                token: pre_gen2_ticket,
                explicit_consent: true,
            },
        ),
        Err(Stale)
    ));
    assert_eq!(hits.load(Ordering::SeqCst), 4);

    let gen2_ticket = Uuid::parse_str(
        w.catalog(&host, "fixture").unwrap()["token"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let refreshed = w
        .probe_catalog(
            &host,
            main_focus(),
            Probe {
                server_id: "fixture".into(),
                token: gen2_ticket,
                explicit_consent: true,
            },
        )
        .unwrap();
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
