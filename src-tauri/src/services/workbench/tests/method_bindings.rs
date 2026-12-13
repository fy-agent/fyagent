use super::*;

fn change(w: &Workspace, request: Value) -> Result<Value> {
    w.update_methods(
        main_focus(),
        serde_json::from_value(request).map_err(|_| UnsafeInput)?,
    )
}

fn method(id: Uuid, refs: Value) -> Value {
    json!({"op":"save","id":id,"expectedRevision":0,
        "content":{"kind":"method","title":"周报","inputs":[],"steps":["整理进度"],"checklist":["确认日期"],
        "contextRefs":refs,"capabilityLockRefs":[]}})
}

#[test]
#[serial_test::serial]
fn methods516_save_cannot_invent_context_references() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://offline.invalid");
    let id = Uuid::new_v4();
    assert!(change(&w, method(id, json!([Uuid::new_v4()]))).is_err());
    assert!(w.methods_view().unwrap()["items"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
#[serial_test::serial]
fn methods516_rebinding_is_explicit_versioned_and_revocable() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://offline.invalid");
    let host = Host::default();
    let id = Uuid::new_v4();
    change(&w, method(id, json!([]))).unwrap();
    let memory = memory::tests::add(&w, "project", "只保留结论");
    let item = &memory["items"][0];
    let binding = json!({"id":item["id"],"version":item["version"]});
    let bind = |bindings: Value| {
        change(
            &w,
            json!({"op":"bindContext","id":id,"expectedRevision":1,"bindings":bindings}),
        )
    };
    assert!(bind(json!([])).is_err());
    assert!(bind(json!([binding, binding])).is_err());
    assert!(bind(json!([{"id":item["id"],"version":999}])).is_err());
    let view = bind(json!([binding])).unwrap();
    assert_eq!(view["items"][0]["currentRevision"], 2);
    assert_eq!(
        view["items"][0]["revisions"][0]["content"]["contextRefs"],
        json!([])
    );
    assert_eq!(
        view["items"][0]["revisions"][1]["content"]["contextRefs"],
        json!([item["id"]])
    );
    assert!(bind(json!([binding])).is_err());
    let preview = |sample| {
        w.preview_method(
            &host,
            main_focus(),
            serde_json::from_value(json!({"id":id,"revision":2,"values":{},"sample":sample}))
                .unwrap(),
        )
    };
    assert!(preview(true).unwrap()["runToken"].is_null());
    let reviewed = preview(false).unwrap();
    assert!(reviewed["runToken"].is_string());
    let package = w
        .preview_export(
            &host,
            main_focus(),
            serde_json::from_value(json!({"id":id,"revision":2})).unwrap(),
        )
        .unwrap();
    let content = package["content"].as_str().unwrap();
    assert!(!content.contains(item["id"].as_str().unwrap()) && !content.contains("只保留结论"));
    let exported = root.path().join("template.json");
    std::fs::write(&exported, content).unwrap();
    let imported = w.import_method(main_focus(), &exported).unwrap();
    let imported = imported["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] != id.to_string())
        .unwrap();
    assert_eq!(imported["revisions"][0]["requiresRebind"], true);
    change(
        &w,
        json!({"op":"bindContext","id":imported["id"],"expectedRevision":1,"bindings":[binding]}),
    )
    .unwrap();
    let prompt = reviewed["text"].as_str().unwrap();
    let source = w.source().unwrap().unwrap().selection().revision;
    let request = |excluded: Value, token: Value| {
        let view=w.inspect_context(serde_json::from_value(json!({"promptText":prompt,"sourceRevision":source,"excludedIds":excluded,"preferProject":[]})).unwrap()).unwrap();
        Submission{request_id:Uuid::new_v4(), explicit_user_dispatch:true,interactive_at_ms:now(),source_revision:source.clone(),prompt_text:prompt.to_owned(),environment:delivery::Environment::Ready,context:serde_json::from_value(json!({"digest":view["digest"],"excludedIds":excluded,"preferProject":[],"runToken":token})).unwrap()}
    };
    let mut invalid = request(json!([item["id"]]), reviewed["runToken"].clone());
    if w.pin_method(&host, &mut invalid).is_ok() {
        assert!(w
            .instructions(prompt, &source, invalid.context.as_ref())
            .is_err());
    }
    let mut confirmed = request(json!([]), preview(false).unwrap()["runToken"].clone());
    w.pin_method(&host, &mut confirmed).unwrap();
    assert!(w
        .instructions(prompt, &source, confirmed.context.as_ref())
        .unwrap()
        .unwrap()
        .contains("只保留结论"));
    w.edit_memory(serde_json::from_value(json!({"expectedRevision":memory["revision"],"change":{"kind":"withdraw","id":item["id"],"version":item["version"]}})).unwrap()).unwrap();
    assert!(w
        .instructions(prompt, &source, confirmed.context.as_ref())
        .is_err());
    let stale = preview(false).unwrap();
    assert!(stale["runToken"].is_null());
    assert_eq!(stale["requiresRebind"], true);
    let withdrawn = json!({"op":"bindContext","id":id,"expectedRevision":2,"bindings":[binding]});
    assert!(change(&w, withdrawn).is_err());
}

#[test]
#[serial_test::serial]
fn methods516_conflicting_required_bindings_are_impossible_but_excludable_ones_are_allowed() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://offline.invalid");
    let id = Uuid::new_v4();
    change(&w, method(id, json!([]))).unwrap();
    memory::tests::add(&w, "personal", "简洁");
    let memory = memory::tests::add(&w, "project", "详细");
    let refs: Vec<_> = memory["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| json!({"id":m["id"],"version":m["version"]}))
        .collect();
    let bind = |items: &[Value]| {
        change(
            &w,
            json!({
                "op":"bindContext","id":id,"expectedRevision":1,"bindings":items
            }),
        )
    };
    assert!(bind(&refs).is_err());
    let view = bind(&refs[1..]).unwrap();
    assert_eq!(view["items"][0]["revisions"][1]["requiresRebind"], false);
}

#[test]
#[serial_test::serial]
fn methods516_list_and_edit_must_reflect_stale_context_revisions() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://offline.invalid");
    let id = Uuid::new_v4();
    change(&w, method(id, json!([]))).unwrap();
    let mut memory = memory::tests::add(&w, "project", "只写结论");
    let key = memory["items"][0]["id"].clone();
    change(
        &w,
        json!({"op":"bindContext","id":id,"expectedRevision":1,
        "bindings":[{"id":key,"version":memory["items"][0]["version"]}]}),
    )
    .unwrap();
    for paused in [true, false] {
        let pause = json!({"expectedRevision":memory["revision"],"change":{
            "kind":"pause","id":key,"version":memory["items"][0]["version"],"paused":paused
        }});
        memory = w
            .edit_memory(serde_json::from_value(pause).unwrap())
            .unwrap();
    }
    let mut edit = method(id, json!([key]));
    edit["expectedRevision"] = json!(2);
    edit["content"]["title"] = json!("月报");
    let saved = change(&w, edit).unwrap();
    let list = w.methods_view().unwrap();
    assert_eq!(list, saved);
    for i in [1, 2] {
        assert_eq!(list["items"][0]["revisions"][i]["requiresRebind"], true);
    }
}

#[test]
#[serial_test::serial]
fn methods516_same_personal_book_in_other_project_requires_rebinding() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let mut w = workspace("https://offline.invalid");
    let id = Uuid::new_v4();
    change(&w, method(id, json!([]))).unwrap();
    let memory = memory::tests::add(&w, "personal", "简洁");
    let entry = &memory["items"][0];
    change(
        &w,
        json!({"op":"bindContext","id":id,"expectedRevision":1,
        "bindings":[{"id":entry["id"],"version":entry["version"]}]}),
    )
    .unwrap();
    w.id = Uuid::new_v4();
    let list = w.methods_view().unwrap();
    assert_eq!(list["items"][0]["revisions"][1]["requiresRebind"], true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn methods516_only_a_confirmed_real_task_can_seed_a_private_editable_draft() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let (url, mut seen) = server().await;
    let w = workspace(&url);
    let host = Host::default();
    let source = w.source().unwrap().unwrap().selection().revision;
    let id = Uuid::new_v4();
    let time = now();
    let preview = |ctx: &Workspace, f, id| {
        let request = serde_json::from_value(json!({"op":"draftFromResult","requestId":id}))
            .map_err(|_| UnsafeInput)?;
        ctx.preview_method(&host, f, request)
    };
    assert!(preview(&w, main_focus(), id).is_err());
    let output = w
        .submit(
            main_focus(),
            Submission {
                request_id: id,
                prompt_text: "内部代号：松针计划".into(),
                source_revision: source,
                explicit_user_dispatch: true,
                context: None,
                interactive_at_ms: time,
                environment: delivery::Environment::Ready,
            },
        )
        .unwrap();
    assert_eq!(output.output_text, "改后");
    let _ = seen.recv().await.unwrap();
    assert!(preview(&w, main_focus(), id).is_err());
    w.confirm(
        serde_json::from_value(json!({"type":"real_task_confirmed","requestId":id,
        "interactiveAtMs":time,"confirmedAtMs":now(),"environment":"ready"}))
        .unwrap(),
    )
    .unwrap();
    let reopened = Workspace::open(w.db.clone()).unwrap();
    let before = reopened.methods_view().unwrap();
    let draft =
        preview(&reopened, main_focus(), id).expect("a confirmed task should offer a draft");
    assert_eq!(draft["requestId"], id.to_string());
    assert_eq!(draft["scope"], json!(w.scope));
    assert_eq!(draft.as_object().unwrap().len(), 3);
    assert_eq!(draft["content"]["kind"], "method");
    assert_eq!(draft["content"]["contextRefs"], json!([]));
    assert_eq!(draft["content"]["capabilityLockRefs"], json!([]));
    assert!(draft["content"]["inputs"].as_array().unwrap().len() >= 2);
    let text = serde_json::to_string(&draft["content"]).unwrap();
    for raw in [
        "改后",
        "松针计划",
        "fixture",
        "offline.invalid",
        &id.to_string(),
    ] {
        assert!(!text.contains(raw));
    }
    assert_eq!(before, reopened.methods_view().unwrap());
    assert_eq!(draft, preview(&w, main_focus(), id).unwrap());
    assert!(preview(
        &w,
        Focus {
            focused: false,
            ..main_focus()
        },
        id
    )
    .is_err());
    let mut other = Workspace::open(w.db.clone()).unwrap();
    other.id = Uuid::new_v4();
    assert!(preview(&other, main_focus(), id).is_err());
    let new_id = Uuid::new_v4();
    let saved = change(
        &w,
        json!({"op":"save","id":new_id,"expectedRevision":0,"content":draft["content"]}),
    )
    .unwrap();
    assert_eq!(saved["items"][0]["revisions"][0]["completedRuns"], 0);
    assert_eq!(saved["items"][0]["revisions"][0]["verified"], false);
    assert!(seen.try_recv().is_err());
    assert_eq!(w.lookup(id, None).unwrap().unwrap().output_text, "改后");
}

#[test]
fn methods516_result_draft_cannot_accept_caller_text_or_replay_as_a_run_request() {
    for request in [
        json!({"op":"draftFromResult","requestId":Uuid::new_v4(),"outputText":"任意文本"}),
        json!({"op":"draftFromResult","requestId":Uuid::new_v4(),"sample":true}),
        json!({"op":"draftFromResult","requestId":Uuid::new_v4(),"id":Uuid::new_v4(),"revision":1,"values":{},"sample":false}),
        json!({"op":"other","requestId":Uuid::new_v4()}),
    ] {
        assert!(serde_json::from_value::<methods::host::PreviewRequest>(request).is_err());
    }
}
