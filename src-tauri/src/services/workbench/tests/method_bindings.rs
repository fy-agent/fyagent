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
