use super::*;
use crate::{
    config::{get_app_config_dir, TestHomeGuard},
    services::change_snapshot::byok::tests::pair,
};
use serde_json::{json, Value};

pub(super) fn workspace(url: &str) -> Workspace {
    let path = get_app_config_dir();
    assert!(path.starts_with(std::env::var_os("FYAGENT_TEST_HOME").unwrap()));
    std::fs::create_dir_all(path).unwrap();
    Workspace::open(Arc::new(pair(url, "https://backup.invalid"))).unwrap()
}
pub(super) fn main_focus() -> Focus {
    Focus {
        window_id: "main".into(),
        epoch: EPOCH.load(Ordering::SeqCst),
        focused: true,
        safe_input: true,
    }
}
#[test]
#[serial_test::serial]
fn task510_draft_clear_and_concurrent_edit_are_versioned() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let ctx = workspace("https://primary.invalid");
    let a = Host::default();
    let b = Host::default();
    assert!(a.draft(&ctx).unwrap().draft.is_none());
    assert!(b.draft(&ctx).unwrap().draft.is_none());
    let draft = FirstDraft {
        content: "first".into(),
        preferred_agent_id: None,
        updated_at_ms: now() - 1,
    };
    let version = a
        .update_draft(&ctx, None, Some(draft.clone()))
        .unwrap()
        .revision;
    assert!(matches!(b.update_draft(&ctx, None, None), Err(Stale)));
    assert_eq!(b.draft(&ctx).unwrap().draft.unwrap().content, "first");
    b.update_draft(&ctx, version, None).unwrap();
    assert!(a.draft(&ctx).unwrap().draft.is_none());
    assert!(matches!(
        a.update_draft(&ctx, version, Some(draft)),
        Err(Stale)
    ));
    assert!(Host::default().draft(&ctx).unwrap().draft.is_none());
}

pub(super) async fn server() -> (String, tokio::sync::mpsc::UnboundedReceiver<Value>) {
    use axum::{response::IntoResponse, routing::post, Json, Router};
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let app=Router::new().route("/v1/responses",post(move |headers:axum::http::HeaderMap,Json(body):Json<Value>|{
        let tx=tx.clone();
        async move{
            assert_eq!(headers["authorization"],"Bearer fixture-only-plain-primary");
            let cr=body["input"]=="cr";
            let reject=body["input"]=="reject";
            let refusal=body["input"]=="refuse";
            let broken=body["input"]=="incomplete";
            tx.send(body).unwrap();
            if reject{return axum::http::StatusCode::BAD_REQUEST.into_response()}
            if refusal{return Json(json!({"object":"response","id":"fixture","model":"text-model","status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"refusal","refusal":"no"}]}]})).into_response()}
            if broken{return Json(json!({"object":"response","status":"in_progress"})).into_response()}
            Json(json!({"object":"response","id":"fixture","model":"text-model","status":"completed",
             "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":if cr {"第一段\r第二段"} else {"改后"}}]}]})).into_response()
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, rx)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn task510_first_use_requires_consent_terminal_artifact_and_one_confirmation() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let (url, mut seen) = server().await;
    let ctx = workspace(&url);
    let source = serde_json::to_value(ctx.source().unwrap().unwrap()).unwrap();
    assert!(!source.to_string().contains("fixture-only"));
    let t = now();
    let id = Uuid::new_v4();
    let dispatch = |id: Uuid, text: &str, consent: bool| {
        ctx.submit(
            main_focus(),
            Submission {
                request_id: id,
                prompt_text: text.into(),
                source_revision: source["revision"].as_str().unwrap().into(),
                explicit_user_dispatch: consent,
                environment: delivery::Environment::Ready,
                context: None,
                interactive_at_ms: t,
            },
        )
    };
    let metric = |id| {
        serde_json::from_value::<Metric>(json!({"requestId":id,"type":"real_task_confirmed","interactiveAtMs":t,"confirmedAtMs":now(),"environment":"ready"})).unwrap()
    };
    assert!(matches!(dispatch(id, "测试", false), Err(UnsafeInput)));
    assert!(ctx.confirm(metric(id)).is_err());
    assert!(serde_json::from_value::<Metric>(json!({"requestId":id,"type":"sample_demo_viewed","interactiveAtMs":t,"confirmedAtMs":now(),"environment":"ready"})).is_err());
    assert_eq!(dispatch(id, "测试", true).unwrap().output_text, "改后");
    let recovered = Workspace::open(ctx.db.clone()).unwrap();
    let view = serde_json::to_value(recovered.review().unwrap().unwrap()).unwrap();
    assert_eq!(view["requestId"], id.to_string());
    assert_eq!(view["interactiveAtMs"], t);
    assert_eq!(view["completed"]["outputText"], "改后");
    assert!(recovered
        .acknowledge(Acknowledge {
            request_id: id,
            explicit_user_review: true
        })
        .is_err());
    assert_eq!(dispatch(id, "测试", true).unwrap().output_text, "改后");
    assert!(matches!(dispatch(id, "不同", true), Err(Stale)));
    assert_eq!(ctx.lookup(id, None).unwrap().unwrap().output_text, "改后");
    assert!(ctx.lookup(Uuid::new_v4(), None).unwrap().is_none());
    let req = seen.try_recv().unwrap();
    assert_eq!(
        req,
        json!({"model":"text-model","input":"测试","store":false,"stream":false})
    );
    ctx.confirm(metric(id)).unwrap();
    assert!(recovered.review().unwrap().is_none());
    let key = ctx.key(&format!("confirmed/{id}"));
    let before = store::read::<Option<Metric>>(&key).unwrap().stamp;
    ctx.confirm(metric(id)).unwrap();
    assert!(before.is_some());
    assert_eq!(store::read::<Option<Metric>>(&key).unwrap().stamp, before);
    let other = Uuid::new_v4();
    for _ in 0..2 {
        assert!(matches!(
            dispatch(other, "incomplete", true),
            Err(PendingVerification)
        ))
    }
    assert!(ctx.confirm(metric(other)).is_err());
    assert_eq!(seen.try_recv().unwrap()["input"], "incomplete");
    assert!(seen.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn task510_only_selected_text_leaves_and_lost_focus_preserves_preview() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let (url, mut seen) = server().await;
    let ctx = workspace(&url);
    let host = Host::default();
    let original = "private选取尾";
    let select = |document_revision| SelectionRequest {
        text: original.into(),
        document_revision,
        start: 7,
        end: 9,
    };
    let grant = |r: Review| ConfirmRequest {
        draft_id: r.draft_id,
        draft_version: r.draft_version,
        document_revision: r.document_revision,
        start: 7,
        end: 9,
    };
    let req = grant(
        host.prepare_selection(&ctx, main_focus(), select(0))
            .unwrap(),
    );
    focus_changed();
    assert!(matches!(
        host.generate(&ctx, main_focus(), req.clone()),
        Err(NotFocused)
    ));
    assert!(seen.try_recv().is_err());
    let req = grant(
        host.prepare_selection(&ctx, main_focus(), select(req.document_revision))
            .unwrap(),
    );
    let result = host.generate(&ctx, main_focus(), req.clone()).unwrap();
    assert_eq!(result.text, original);
    let request = seen.try_recv().unwrap();
    assert_eq!(request["input"], "选取");
    assert!(!request.to_string().contains("private"));
    assert!(host.generate(&ctx, main_focus(), req.clone()).is_err());
    focus_changed();
    let replace = ReplaceRequest {
        action_id: Uuid::new_v4().to_string(),
        draft_id: req.draft_id,
        draft_version: req.draft_version,
        document_revision: req.document_revision,
        start: 7,
        end: 9,
    };
    assert!(matches!(
        host.replace(&ctx, main_focus(), replace),
        Err(NotFocused)
    ));
    let restored = Host::default().read(&ctx).unwrap();
    assert_eq!(restored.text, original);
    assert_eq!(restored.draft.unwrap().proposed, "改后");
    assert!(seen.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn task510_resume_after_verified_delivery_before_preview_commit() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let (url, mut seen) = server().await;
    let ctx = workspace(&url);
    let host = Host::default();
    let f = main_focus();
    let r = host
        .prepare_selection(
            &ctx,
            f.clone(),
            SelectionRequest {
                text: "private选取尾".into(),
                document_revision: 0,
                start: 7,
                end: 9,
            },
        )
        .unwrap();
    let id = Uuid::parse_str(&r.draft_id).unwrap();
    let req = ConfirmRequest {
        draft_id: r.draft_id,
        draft_version: r.draft_version,
        document_revision: r.document_revision,
        start: 7,
        end: 9,
    };
    let source = ctx.source().unwrap().unwrap().selection();
    let ticket = host
        .edit(&ctx, Some(&f), true, |s| {
            s.begin(f.clone(), req.clone(), &source)
        })
        .unwrap();
    ctx.send(
        f,
        id,
        NonZeroU64::MIN,
        ticket.selection().to_owned(),
        source.revision,
        None,
    )
    .unwrap();
    assert!(matches!(ctx.lookup(id, None), Err(Stale)));
    drop(ticket);
    drop(host);
    let reopened = Host::default();
    let snapshot = reopened.read(&ctx).unwrap();
    assert!(snapshot.pending_id.is_none());
    assert_eq!(snapshot.draft.unwrap().proposed, "改后");
    assert!(reopened
        .replace(
            &ctx,
            main_focus(),
            ReplaceRequest {
                action_id: Uuid::new_v4().to_string(),
                draft_id: req.draft_id,
                draft_version: req.draft_version,
                document_revision: req.document_revision,
                start: 7,
                end: 9
            }
        )
        .is_err());
    assert_eq!(seen.try_recv().unwrap()["input"], "选取");
    assert!(seen.try_recv().is_err());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn task510_completed_but_unusable_is_not_a_rejection() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let (url, _seen) = server().await;
    let ctx = workspace(&url);
    let id = Uuid::new_v4();
    let source = ctx.source().unwrap().unwrap().selection();
    assert!(matches!(
        ctx.send(
            main_focus(),
            id,
            NonZeroU64::MIN,
            "refuse".into(),
            source.revision,
            None
        ),
        Err(PendingVerification)
    ));
}
#[test]
#[serial_test::serial]
fn task510_probe_never_repairs_or_falls_back_from_a_missing_direct_pointer() {
    use crate::{
        live::engine::DeviceStore,
        mode::state::{self, ModeState},
        settings,
    };
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let ctx = workspace("https://primary.invalid");
    let mode = ModeState::default();
    state::update(&DeviceStore::for_device(), |s| {
        s.apps
            .entry("codex".into())
            .or_default()
            .set_mode_state(mode)
    })
    .unwrap();
    ctx.db
        .set_current_provider("codex", "plain-primary")
        .unwrap();
    let old = settings::get_settings();
    let mut cfg = old.clone();
    cfg.current_provider_codex = Some("stale".into());
    settings::replace_settings_in_memory_for_test(cfg);
    let file = get_app_config_dir().join("settings.json");
    std::fs::write(&file, br#"{"currentProviderCodex":"stale"}"#).unwrap();
    let before = std::fs::read(&file).unwrap();
    let probe = ctx.source();
    settings::replace_settings_in_memory_for_test(old);
    assert!(probe.unwrap().is_none());
    assert_eq!(std::fs::read(&file).unwrap(), before);
}

#[test]
#[serial_test::serial]
fn task510_late_clear_must_not_remove_new_revision_in_the_same_window() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let ctx = workspace("https://primary.invalid");
    let host = Host::default();
    let draft = |text: &str, n| FirstDraft {
        content: text.into(),
        preferred_agent_id: None,
        updated_at_ms: n,
    };
    host.draft(&ctx).unwrap();
    host.update_draft(&ctx, None, Some(draft("A", now())))
        .unwrap();
    let original = host.draft(&ctx).unwrap().revision;
    host.update_draft(&ctx, original, Some(draft("B", now() - 10000)))
        .unwrap();
    assert!(matches!(
        host.update_draft(&ctx, original, None),
        Err(Stale)
    ));
    assert_eq!(host.draft(&ctx).unwrap().draft.unwrap().content, "B");
}

#[test]
#[serial_test::serial]
fn project511_different_active_projects_do_not_share_draft_storage() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let ctx = workspace("https://primary.invalid");
    let a = Host::default();
    a.draft(&ctx).unwrap();
    let draft = FirstDraft {
        content: "A-only".into(),
        preferred_agent_id: None,
        updated_at_ms: now() - 1,
    };
    a.update_draft(&ctx, None, Some(draft)).unwrap();
    let id = Uuid::new_v4();
    let catalog = json!({"selected":id,"epoch":Uuid::new_v4(),"projects":[{"id":id,"name":"B","updatedAtMs":now()}]});
    store::write(&ctx.key("projects"), None, &catalog, || true).unwrap();
    let b = Workspace::open(ctx.db.clone()).unwrap();
    assert!(Host::default().draft(&b).unwrap().draft.is_none());
    assert_ne!(ctx.id, b.id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn project511_switch_back_revokes_old_views_and_only_hides_the_index() {
    use projects::{Create, Index, Next, Read, Target};
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let (url, mut seen) = server().await;
    let a = workspace(&url);
    let id = Uuid::new_v4();
    let version = a.source().unwrap().unwrap().selection().revision;
    let send = |id: Uuid, text: &str| {
        a.send(
            main_focus(),
            id,
            NonZeroU64::MIN,
            text.to_owned(),
            version.clone(),
            Some((now(), None)),
        )
    };
    send(id, "a-private-prompt").unwrap();
    let other = Uuid::new_v4();
    assert!(matches!(
        send(other, "incomplete"),
        Err(PendingVerification)
    ));
    let read = |ctx: &Workspace| {
        ctx.project(Read {
            project_id: Some(ctx.id),
        })
        .unwrap()
    };
    let revision = |v: &Value| v["current"]["revision"].as_str().unwrap().to_owned();
    let view = read(&a);
    assert_eq!(view["current"]["items"].as_array().unwrap().len(), 2);
    assert_eq!(view["current"]["pendingItems"].as_array().unwrap().len(), 1);
    assert_eq!(
        view["current"]["resume"]["lastCompletedItemId"],
        id.to_string()
    );
    assert!(!view.to_string().contains("改后"));
    assert!(!view.to_string().contains("a-private"));
    let old = || Index {
        project_id: a.id,
        item_id: id,
        scope: a.scope,
        revision: revision(&view),
    };
    assert_eq!(a.open_item(old()).unwrap()["outputText"], "改后");
    let req_id = Uuid::new_v4();
    let create = || Create {
        name: "项目 B".to_owned(),
        request_id: req_id,
        scope: a.scope,
        revision: revision(&view),
    };
    let new_view = a.create(create()).unwrap();
    let b = Workspace::open(a.db.clone()).unwrap();
    assert_ne!(b.id, a.id);
    assert!(b.verify_scope(None).is_err());
    assert_eq!(b.create(create()).unwrap(), new_view);
    assert_eq!(new_view["projects"].as_array().unwrap().len(), 2);
    assert!(new_view["current"]["items"].as_array().unwrap().is_empty());
    assert!(b.open_item(old()).is_err());
    assert!(b.remove(old()).is_err());
    assert!(b
        .project(Read {
            project_id: Some(a.id)
        })
        .is_err());
    assert!(b.lookup(id, None).unwrap().is_none());
    let switched = b
        .select(Target {
            project_id: a.id,
            scope: b.scope,
            revision: revision(&new_view),
        })
        .unwrap();
    let active = Workspace::open(b.db.clone()).unwrap();
    assert_eq!(active.id, a.id);
    assert!(active.verify_scope(None).is_err());
    assert!(active.verify_scope(a.scope).is_err());
    assert!(active.remove(old()).is_err());
    let edited = active
        .set_next(Next {
            project_id: a.id,
            next_step: "写复盘".into(),
            scope: active.scope,
            revision: revision(&switched),
        })
        .unwrap();
    assert_eq!(edited["current"]["resume"]["nextStep"], "写复盘");
    let remove = |item_id| Index {
        project_id: a.id,
        item_id,
        scope: active.scope,
        revision: revision(&edited),
    };
    assert!(matches!(
        active.remove(remove(other)),
        Err(PendingVerification)
    ));
    let hidden = active.remove(remove(id)).unwrap();
    assert_eq!(hidden["removedItemId"], id.to_string());
    assert!(active.remove(remove(id)).is_err());
    assert_eq!(hidden["current"]["items"].as_array().unwrap().len(), 1);
    assert!(hidden["current"]["resume"]["lastCompletedItemId"].is_null());
    assert_eq!(
        active.lookup(id, None).unwrap().unwrap().output_text,
        "改后"
    );
    let raw = active
        .export_history(&Target {
            project_id: a.id,
            scope: active.scope,
            revision: revision(&hidden),
        })
        .unwrap();
    let json = String::from_utf8(raw).unwrap();
    assert!(json.contains("removedFromIndex"));
    assert!(json.contains(&id.to_string()));
    assert!(
        !json.contains("项目 B")
            && !json.contains("a-private")
            && !json.contains("改后")
            && !json.contains("fixture-only")
    );
    assert!(seen.try_recv().is_ok());
    assert!(seen.try_recv().is_ok());
    assert!(seen.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn project511_lookup_index_and_recovery_agree_after_crash_before_journal_ack() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let (url, mut seen) = server().await;
    let ctx = workspace(&url);
    let id = Uuid::new_v4();
    let revision = ctx.source().unwrap().unwrap().selection().revision;
    ctx.send(
        main_focus(),
        id,
        NonZeroU64::MIN,
        "only".into(),
        revision,
        Some((now(), None)),
    )
    .unwrap();
    let path = get_app_config_dir().join("delivery-v1.sqlite3");
    let db = rusqlite::Connection::open(path).unwrap();
    let unknown =
        serde_json::to_string(&crate::services::delivery_contract::Receipt::OutcomeUnknown)
            .unwrap();
    assert_eq!(
        db.execute(
            "UPDATE action_receipts SET receipt=?1 WHERE action_key=?2",
            rusqlite::params![unknown, id.as_bytes().as_slice()]
        )
        .unwrap(),
        1
    );
    let reopened = Workspace::open(ctx.db.clone()).unwrap();
    assert!(reopened.lookup(id, None).unwrap().is_some());
    let view = reopened
        .project(projects::Read { project_id: None })
        .unwrap();
    assert_eq!(view["current"]["items"][0]["stage"], "completed");
    assert_eq!(
        db.query_row("SELECT receipt FROM action_receipts", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        unknown
    );
    assert!(seen.try_recv().is_ok() && seen.try_recv().is_err());
    db.execute("DELETE FROM action_receipts", []).unwrap();
    assert!(reopened.lookup(id, None).unwrap().is_none());
    assert!(!reopened.outcomes().unwrap()[0].completed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn task510_rewrite_malformed_line_break_must_not_become_terminal() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let (url, _seen) = server().await;
    let ctx = workspace(&url);
    let id = Uuid::new_v4();
    let version = ctx.source().unwrap().unwrap().selection().revision;
    assert!(matches!(
        ctx.send(
            main_focus(),
            id,
            NonZeroU64::MIN,
            "cr".into(),
            version,
            None
        ),
        Err(PendingVerification)
    ));
    assert!(!ctx.outcomes().unwrap()[0].completed);
}

#[test]
#[serial_test::serial]
fn project511_route_rotation_preserves_local_drafts_but_rejects_old_scope() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let a = workspace("https://primary.invalid");
    let host = Host::default();
    let draft = FirstDraft {
        content: "local".into(),
        preferred_agent_id: None,
        updated_at_ms: now(),
    };
    host.update_draft(&a, None, Some(draft)).unwrap();
    // Simulate a replacement business database with a fresh route identity
    // in the same isolated local profile.
    let b = workspace("https://primary.invalid");
    assert_eq!(a.id, b.id);
    assert!(b.verify_scope(None).is_err());
    assert!(b.verify_scope(a.scope).is_err());
    assert_eq!(host.draft(&b).unwrap().draft.unwrap().content, "local");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn task510_restart_must_not_send_a_new_request_while_review_is_pending() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let (url, mut seen) = server().await;
    let ctx = workspace(&url);
    let source = ctx.source().unwrap().unwrap().selection().revision;
    let id = Uuid::new_v4();
    let submit = |ctx: &Workspace, id| {
        ctx.submit(
            main_focus(),
            Submission {
                request_id: id,
                prompt_text: "incomplete".into(),
                source_revision: source.clone(),
                explicit_user_dispatch: true,
                environment: delivery::Environment::Ready,
                context: None,
                interactive_at_ms: now(),
            },
        )
    };
    assert!(matches!(submit(&ctx, id), Err(PendingVerification)));
    assert!(seen.try_recv().is_ok());
    let reopened = Workspace::open(ctx.db.clone()).unwrap();
    let retry = submit(&reopened, Uuid::new_v4());
    assert!(
        seen.try_recv().is_err(),
        "unresolved send was dispatched again on restart"
    );
    assert!(matches!(retry, Err(Stale)));
    let review = serde_json::to_value(reopened.review().unwrap().unwrap()).unwrap();
    assert_eq!(review["requestId"], id.to_string());
    assert!(review["completed"].is_null());
    let ack = |request_id, explicit_user_review| {
        reopened.acknowledge(Acknowledge {
            request_id,
            explicit_user_review,
        })
    };
    assert!(ack(id, false).is_err());
    assert!(ack(Uuid::new_v4(), true).is_err());
    assert!(ack(id, true).is_ok());
    assert!(ack(id, true).is_ok());
    let again = Workspace::open(ctx.db.clone()).unwrap();
    assert!(again.review().unwrap().is_none());
    let view = again.project(projects::Read { project_id: None }).unwrap();
    assert!(view["current"]["pendingItems"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(view["current"]["items"][0]["stage"], "unknown");
    assert!(view["current"]["resume"]["lastCompletedItemId"].is_null());
    assert!(seen.try_recv().is_err());
    assert!(matches!(
        submit(&again, Uuid::new_v4()),
        Err(PendingVerification)
    ));
    assert!(seen.try_recv().is_ok());
    assert!(seen.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn memory513_detected_credentials_block_before_delivery_and_are_not_recoverable_as_content() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let (url, mut seen) = server().await;
    let ctx = workspace(&url);
    let source = ctx.source().unwrap().unwrap().selection().revision;
    let id = Uuid::new_v4();
    let r = ctx.submit(
        main_focus(),
        Submission {
            request_id: id,
            prompt_text: "请整理\nAPI_KEY=fixture_private_do_not_send".into(),
            source_revision: source,
            explicit_user_dispatch: true,
            environment: delivery::Environment::Ready,
            context: None,
            interactive_at_ms: now(),
        },
    );
    assert!(
        seen.try_recv().is_err(),
        "a sensitive test value reached the simulated provider"
    );
    assert!(matches!(r, Err(UnsafeInput)));
    assert!(ctx.lookup(id, None).unwrap().is_none());
    assert!(ctx.review().unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn task510_definite_rejection_preserves_previous_review_across_restart() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let (url, mut seen) = server().await;
    let ctx = workspace(&url);
    let source = ctx.source().unwrap().unwrap().selection().revision;
    let t = now();
    let id = Uuid::new_v4();
    let submit = |request_id, text: &str| {
        ctx.submit(
            main_focus(),
            Submission {
                request_id,
                prompt_text: text.into(),
                source_revision: source.clone(),
                explicit_user_dispatch: true,
                environment: delivery::Environment::Ready,
                context: None,
                interactive_at_ms: t,
            },
        )
    };
    submit(id, "原始").unwrap();
    assert!(matches!(submit(Uuid::new_v4(), "reject"), Err(Failed)));
    assert!(matches!(submit(Uuid::new_v4(), "reject"), Err(Failed)));
    let recovered = Workspace::open(ctx.db.clone()).unwrap();
    let view = serde_json::to_value(recovered.review().unwrap().unwrap()).unwrap();
    assert_eq!(view["requestId"], id.to_string());
    assert_eq!(view["interactiveAtMs"], t);
    assert_eq!(view["completed"]["outputText"], "改后");
    recovered.confirm(serde_json::from_value(json!({"requestId":id,"type":"real_task_confirmed","interactiveAtMs":t,"confirmedAtMs":now(),"environment":"ready"})).unwrap()).unwrap();
    assert!(recovered.review().unwrap().is_none());
    assert_eq!(&**recovered.confirmed_result(id).unwrap(), "改后");
    let replacement = Uuid::new_v4();
    submit(replacement, "新成果").unwrap();
    assert!(recovered.confirmed_result(id).is_err());
    for expected in ["原始", "reject", "reject", "新成果"] {
        assert_eq!(seen.try_recv().unwrap()["input"], expected)
    }
    assert!(seen.try_recv().is_err());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn task510_manually_checked_unknown_keeps_the_previous_unconfirmed_completion() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let (url, mut seen) = server().await;
    let w = workspace(&url);
    let source = w.source().unwrap().unwrap().selection().revision;
    let t = now();
    let submit = |request_id, text: &str| {
        w.submit(
            main_focus(),
            Submission {
                request_id,
                prompt_text: text.into(),
                explicit_user_dispatch: true,
                source_revision: source.clone(),
                environment: delivery::Environment::Ready,
                context: None,
                interactive_at_ms: t,
            },
        )
    };
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    submit(first, "已完成").unwrap();
    assert!(matches!(
        submit(second, "incomplete"),
        Err(PendingVerification)
    ));
    w.acknowledge(Acknowledge {
        request_id: second,
        explicit_user_review: true,
    })
    .unwrap();
    let reopened = Workspace::open(w.db.clone()).unwrap();
    let view = serde_json::to_value(reopened.review().unwrap().unwrap()).unwrap();
    assert_eq!(view["requestId"], first.to_string());
    assert_eq!(view["interactiveAtMs"], t);
    assert_eq!(view["completed"]["outputText"], "改后");
    assert!(reopened.confirmed_result(first).is_err());
    reopened.confirm(serde_json::from_value(json!({"requestId":first,"type":"real_task_confirmed","interactiveAtMs":t,"confirmedAtMs":now(),"environment":"ready"})).unwrap()).unwrap();
    assert_eq!(&**reopened.confirmed_result(first).unwrap(), "改后");
    assert!(reopened.confirmed_result(second).is_err());
    assert_eq!(seen.try_recv().unwrap()["input"], "已完成");
    assert_eq!(seen.try_recv().unwrap()["input"], "incomplete");
    assert!(seen.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn methods516_only_an_exact_pinned_run_counts_even_after_rollback() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let (url, mut seen) = server().await;
    let ctx = workspace(&url);
    let id = Uuid::new_v4();
    let host = Host::default();
    let parse = serde_json::from_value;
    for (rev, text) in ["初稿", "修订", "定稿"].iter().enumerate() {
        ctx.update_methods(main_focus(),parse(json!({"op":"save","id":id,"expectedRevision":rev,"content":{"kind":"instruction","title":"简写","inputs":["正文"],"template":format!("{text} {{{{正文}}}}"),"shortcutTag":"简写"}})).unwrap()).unwrap();
    }
    let preview = |sample| {
        ctx.preview_method(
            &host,
            main_focus(),
            serde_json::from_value(
                json!({"id":id,"revision":3,"values":{"正文":"一周进度"},"sample":sample}),
            )
            .unwrap(),
        )
        .unwrap()
    };
    assert!(preview(true)["runToken"].is_null());
    assert!(ctx.read_first_use_sample().unwrap().is_none());
    ctx.observe_first_use(
        serde_json::from_value(json!({"environment":"ready","interactiveAtMs":now()})).unwrap(),
        crate::settings::FirstUseGuideState::Pending,
    )
    .unwrap();
    let source = ctx.source().unwrap().unwrap().selection().revision;
    let t = now();
    let request_id = Uuid::new_v4();
    let make = |token: Value, text: &str| {
        let view=ctx.inspect_context(serde_json::from_value(json!({"promptText":text,"sourceRevision":source,"excludedIds":[],"preferProject":[]})).unwrap()).unwrap();
        Submission{request_id,explicit_user_dispatch:true,interactive_at_ms:t,source_revision:source.clone(),prompt_text:text.into(),environment:delivery::Environment::Ready,context:serde_json::from_value(json!({"digest":view["digest"],"excludedIds":[],"preferProject":[],"runToken":token})).unwrap()}
    };
    let p = preview(false);
    let text = p["text"].as_str().unwrap();
    let mut wrong = make(p["runToken"].clone(), "篡改");
    assert!(ctx.pin_method(&host, &mut wrong).is_err());
    assert!(ctx
        .pin_method(&host, &mut make(p["runToken"].clone(), text))
        .is_err());
    assert!(seen.try_recv().is_err());
    let mut req = make(preview(false)["runToken"].clone(), text);
    ctx.pin_method(&host, &mut req).unwrap();
    ctx.update_methods(
        main_focus(),
        parse(json!({"op":"rollback","id":id,"expectedRevision":3,"targetRevision":1})).unwrap(),
    )
    .unwrap();
    ctx.submit(main_focus(), req).unwrap();
    let body = seen.try_recv().unwrap();
    assert_eq!(body["input"], "定稿 一周进度");
    let reopened = Workspace::open(ctx.db.clone()).unwrap();
    assert_eq!(
        reopened.methods_view().unwrap()["items"][0]["revisions"][2]["completedRuns"],
        0
    );
    for _ in 0..2 {
        reopened.confirm(serde_json::from_value(json!({"requestId":request_id,"type":"real_task_confirmed","interactiveAtMs":t,"confirmedAtMs":now(),"environment":"ready"})).unwrap()).unwrap();
    }
    let v = reopened.methods_view().unwrap();
    let sample = serde_json::to_value(reopened.read_first_use_sample().unwrap()).unwrap();
    assert_eq!(sample["completed"], true);
    assert!(sample["reusedWithin7Days"].is_null());
    assert_eq!(v["items"][0]["currentRevision"], 4);
    assert_eq!(v["items"][0]["revisions"][2]["completedRuns"], 1);
    assert_eq!(v["items"][0]["revisions"][3]["completedRuns"], 0);
}

#[test]
#[serial_test::serial]
fn methods516_export_matches_preview_is_one_use_and_import_always_forks() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let ctx = workspace("https://offline.invalid");
    let id = Uuid::new_v4();
    let host = Host::default();
    ctx.update_methods(main_focus(),serde_json::from_value(json!({"op":"save","id":id,"expectedRevision":0,"content":{"kind":"method","title":"每周复盘","inputs":["日期"],"steps":["汇总 {{日期}} 的内容"],"checklist":["核对日期"],"contextRefs":[],"capabilityLockRefs":[]}})).unwrap()).unwrap();
    let preview = || {
        ctx.preview_export(
            &host,
            main_focus(),
            serde_json::from_value(json!({"id":id,"revision":1})).unwrap(),
        )
        .unwrap()
    };
    let req = |v: &Value| serde_json::from_value(json!({"token":v["token"]})).unwrap();
    let p = preview();
    let path = root.path().join("复盘.json");
    assert_eq!(
        ctx.export_method(&host, req(&p), || Ok(None)).unwrap()["status"],
        "cancelled"
    );
    assert!(ctx.export_method(&host, req(&p), || panic!()).is_err());
    assert!(!path.exists());
    let p = preview();
    assert_eq!(
        ctx.export_method(&host, req(&p), || Ok(Some(path.clone())))
            .unwrap()["status"],
        "exported"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), p["content"]);
    let v = ctx.import_method(main_focus(), &path).unwrap();
    let rows = v["items"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_ne!(rows[0]["id"], rows[1]["id"]);
}

mod method_bindings;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn task510_real_attempt_survives_restart_and_waits_for_a_verified_confirmation() {
    use crate::settings::FirstUseGuideState::{Dismissed, Pending};
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let (url, mut seen) = server().await;
    let ctx = workspace(&url);
    let interactive = now() - 45_000;
    let attempt = |environment: &str, at| {
        serde_json::from_value::<FirstUseObservation>(
            json!({"environment":environment, "interactiveAtMs":at}),
        )
        .unwrap()
    };
    assert!(ctx.read_first_use_sample().unwrap().is_none());
    assert!(ctx
        .observe_first_use(attempt("ready", interactive), Dismissed)
        .is_err());
    for invalid in [
        json!({"environment":"probing","interactiveAtMs":interactive}),
        json!({"environment":"ready","interactiveAtMs":interactive,"prompt":"never saved"}),
        json!({"environment":"sample_demo","interactiveAtMs":interactive}),
    ] {
        assert!(serde_json::from_value::<FirstUseObservation>(invalid).is_err());
    }
    assert!(ctx.observe_first_use(attempt("ready", 0), Pending).is_err());
    assert!(ctx
        .observe_first_use(attempt("ready", now() + 60_000), Pending)
        .is_err());
    assert!(ctx.read_first_use_sample().unwrap().is_none());
    ctx.observe_first_use(attempt("missing_account", interactive), Pending)
        .unwrap();
    let view = ctx
        .project(projects::Read {
            project_id: Some(ctx.id),
        })
        .unwrap();
    ctx.create(projects::Create {
        name: "新项目".into(),
        request_id: Uuid::new_v4(),
        scope: ctx.scope,
        revision: view["current"]["revision"].as_str().unwrap().into(),
    })
    .unwrap();
    let recovered = Workspace::open(ctx.db.clone()).unwrap();
    assert_ne!(ctx.id, recovered.id);
    assert!(recovered.verify_scope(ctx.scope).is_err());
    let ctx = recovered.clone();
    recovered
        .observe_first_use(attempt("ready", now()), Pending)
        .unwrap();
    let sample = || serde_json::to_value(recovered.read_first_use_sample().unwrap()).unwrap();
    let pending = json!({"kind":"real","environment":"missing_account","completed":false,"elapsedMs":null,"reusedWithin7Days":null});
    assert_eq!(sample(), pending);
    assert!(seen.try_recv().is_err());
    let source = serde_json::to_value(ctx.source().unwrap().unwrap()).unwrap();
    let id = Uuid::new_v4();
    let resumed = now();
    let metric = |at| {
        serde_json::from_value::<Metric>(json!({"requestId":id,"type":"real_task_confirmed","interactiveAtMs":resumed,"confirmedAtMs":at,"environment":"ready"})).unwrap()
    };
    assert!(ctx.confirm(metric(now())).is_err());
    ctx.submit(
        main_focus(),
        Submission {
            request_id: id,
            prompt_text: "真实任务测试".into(),
            source_revision: source["revision"].as_str().unwrap().into(),
            explicit_user_dispatch: true,
            environment: delivery::Environment::Ready,
            context: None,
            interactive_at_ms: resumed,
        },
    )
    .unwrap();
    assert_eq!(sample(), pending);
    let confirmed = now();
    ctx.confirm(metric(confirmed)).unwrap();
    ctx.confirm(metric(confirmed + 1)).unwrap();
    assert_eq!(
        sample(),
        json!({"kind":"real","environment":"missing_account","completed":true,
        "elapsedMs":confirmed-interactive,"reusedWithin7Days":null})
    );
    assert!(seen.try_recv().is_ok());
    assert!(seen.try_recv().is_err());
}
