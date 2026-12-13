use super::*;
use crate::{
    config::{get_app_config_dir, TestHomeGuard},
    services::change_snapshot::byok::tests::pair,
};
use serde_json::{json, Value};

fn workspace(url: &str) -> Workspace {
    let path = get_app_config_dir();
    assert!(path.starts_with(std::env::var_os("FYAGENT_TEST_HOME").unwrap()));
    std::fs::create_dir_all(path).unwrap();
    Workspace::open(Arc::new(pair(url, "https://backup.invalid"))).unwrap()
}
fn main_focus() -> Focus {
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
    assert!(a.draft(&ctx).unwrap().is_none());
    assert!(b.draft(&ctx).unwrap().is_none());
    let draft = FirstDraft {
        content: "first".into(),
        preferred_agent_id: None,
        updated_at_ms: now() - 1,
    };
    a.update_draft(&ctx, Some(draft.clone())).unwrap();
    assert!(matches!(b.update_draft(&ctx, None), Err(Stale)));
    assert_eq!(b.draft(&ctx).unwrap().unwrap().content, "first");
    b.update_draft(&ctx, None).unwrap();
    assert!(a.draft(&ctx).unwrap().is_none());
    assert!(matches!(a.update_draft(&ctx, Some(draft)), Err(Stale)));
    assert!(Host::default().draft(&ctx).unwrap().is_none());
}

async fn server() -> (String, tokio::sync::mpsc::UnboundedReceiver<Value>) {
    use axum::{routing::post, Json, Router};
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let app=Router::new().route("/v1/responses",post(move |headers:axum::http::HeaderMap,Json(body):Json<Value>|{
        let tx=tx.clone();
        async move{
            assert_eq!(headers["authorization"],"Bearer fixture-only-plain-primary");
            let broken=body["input"]=="incomplete";
            tx.send(body).unwrap();
            if broken{return Json(json!({"object":"response","status":"in_progress"}))}
            Json(json!({"object":"response","id":"fixture","model":"text-model","status":"completed",
             "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"改后"}]}]}))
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
    assert_eq!(dispatch(id, "测试", true).unwrap().output_text, "改后");
    assert!(matches!(dispatch(id, "不同", true), Err(Stale)));
    let req = seen.try_recv().unwrap();
    assert_eq!(
        req,
        json!({"model":"text-model","input":"测试","store":false,"stream":false})
    );
    ctx.confirm(metric(id)).unwrap();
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
    let req = grant(host.prepare(&ctx, main_focus(), select(0)).unwrap());
    focus_changed();
    assert!(matches!(
        host.generate(&ctx, main_focus(), req.clone()),
        Err(NotFocused)
    ));
    assert!(seen.try_recv().is_err());
    let req = grant(
        host.prepare(&ctx, main_focus(), select(req.document_revision))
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
