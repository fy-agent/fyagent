use super::*;
use serde_json::from_value;

const NOW: u64 = 1_800_000_000_000;
const WEEK: u64 = 7 * 24 * 60 * 60 * 1000;

fn uid(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn method() -> Value {
    json!({"kind":"method","title":"每周复盘","inputs":["日期"],
        "steps":["收集 {{日期}} 的记录", "汇总进展"],
        "checklist":["核对 {{日期}}"],"contextRefs":[],"capabilityLockRefs":[]})
}

fn instruction(text: &str) -> Value {
    json!({"kind":"instruction","title":"简写","inputs":["正文"],"template":text,"shortcutTag":"简写"})
}

fn changes(id: Uuid, revision: u32, content: Value) -> Change {
    from_value(json!({"op":"save","id":id,"expectedRevision":revision,"content":content})).unwrap()
}

fn rollback(id: Uuid, expected: u32, target: u32) -> Change {
    from_value(json!({"op":"rollback","id":id,"expectedRevision":expected,"targetRevision":target}))
        .unwrap()
}

fn args(value: &str) -> BTreeMap<String, String> {
    BTreeMap::from([("日期".into(), value.into())])
}

fn sample() -> Book {
    let mut b = Book::default();
    b.apply(changes(uid(1), 0, method()), NOW).unwrap();
    b
}

#[test]
fn preview_substitutes_once_in_order_and_preserves_both_existing_result_and_book() {
    let b = sample();
    let before = serde_json::to_vec(&b).unwrap();
    let week1 = b.preview(uid(1), 1, &args("第一周"), true).unwrap();
    let week2 = b
        .preview(uid(1), 1, &args("第二周 {{日期}}"), false)
        .unwrap();
    assert!(week1.sample && !week2.sample);
    assert!(week1.text.contains("收集 第一周 的记录") && !week1.text.contains("第二周"));
    assert!(week2.text.contains("收集 第二周 {{日期}} 的记录"));
    assert!(week2.text.find("汇总进展") < week2.text.find("核对 第二周"));
    assert!(!week2.requires_rebind);
    assert_eq!(week2.id, uid(1));
    assert_eq!(week2.revision, 1);
    assert_eq!(before, serde_json::to_vec(&b).unwrap());
    assert_eq!(b.view(NOW)["items"][0]["revisions"][0]["verified"], false);
}

#[test]
fn stale_changes_invalid_placeholders_and_missing_or_extra_inputs_leave_no_revision() {
    let mut b = sample();
    let before = b.view(NOW);
    assert!(matches!(
        b.apply(changes(uid(1), 0, method()), NOW),
        Err(Error::Stale)
    ));
    assert!(b.apply(rollback(uid(1), 1, 2), NOW).is_err());
    assert!(b
        .apply(changes(uid(1), 1, instruction("{{正文}}")), NOW)
        .is_err());
    for template in [
        "{{正文",
        "正文}}",
        "{{}}",
        "{{未知}}",
        "{{正文}}{{正文}",
        "无变量",
    ] {
        assert!(b
            .apply(changes(uid(2), 0, instruction(template)), NOW)
            .is_err());
    }
    for invalid in [
        BTreeMap::new(),
        args(" "),
        BTreeMap::from([("日期".into(), "今天".into()), ("额外".into(), "x".into())]),
    ] {
        assert!(b.preview(uid(1), 1, &invalid, false).is_err());
    }
    assert!(matches!(
        b.preview(uid(1), 1, &args("api_key=synthetic"), false),
        Err(Error::Unsafe)
    ));
    assert_eq!(before, b.view(NOW));
}

#[test]
fn rollback_adds_v4_and_in_flight_instruction_stays_on_v3() {
    let mut b = Book::default();
    for rev in 0..3 {
        let text = format!("v{} {{{{正文}}}}", rev + 1);
        b.apply(
            changes(uid(1), rev, instruction(&text)),
            NOW + u64::from(rev),
        )
        .unwrap();
    }
    let values = BTreeMap::from([("正文".into(), "草稿".into())]);
    let running = b.preview(uid(1), 3, &values, false).unwrap();
    b.apply(rollback(uid(1), 3, 1), NOW + 3).unwrap();
    assert_eq!(running.text, "v3 草稿");
    assert_eq!(
        b.preview(uid(1), 3, &values, false).unwrap().text,
        "v3 草稿"
    );
    assert_eq!(
        b.preview(uid(1), 4, &values, false).unwrap().text,
        "v1 草稿"
    );
    let view = b.view(NOW + 3);
    let item = &view["items"][0];
    assert_eq!(item["currentRevision"], 4);
    assert_eq!(item["revisions"][3]["parentRevision"], 3);
    assert_eq!(item["revisions"][3]["restoredFrom"], 1);
    assert_eq!(
        item["revisions"][0]["content"],
        item["revisions"][3]["content"]
    );
    let restored: Book = from_value(serde_json::to_value(&b).unwrap()).unwrap();
    assert_eq!(view, restored.view(NOW + 3));
}

fn bound() -> Value {
    let mut body = method();
    body["contextRefs"] = json!([uid(701)]);
    body["capabilityLockRefs"] = json!([uid(702)]);
    body
}

#[test]
fn rollback_and_share_never_restore_personal_bindings_or_completed_status() {
    let id = uid(1);
    let mut b = Book::default();
    b.apply(changes(id, 0, bound()), NOW).unwrap();
    b.record_verified(id, 1, uid(44), NOW + 1, false).unwrap();
    b.record_verified(id, 1, uid(45), NOW + 2, false).unwrap();
    b.apply(changes(id, 1, method()), NOW + 3).unwrap();
    b.apply(rollback(id, 2, 1), NOW + 4).unwrap();
    let v = b.view(NOW + 4);
    assert_eq!(v["items"][0]["revisions"][0]["verified"], true);
    assert_eq!(v["items"][0]["revisions"][2]["verified"], false);
    let reset = b.preview(id, 3, &args("下周"), true).unwrap();
    assert!(
        reset.requires_rebind
            && reset.context_refs.is_empty()
            && reset.capability_lock_refs.is_empty()
    );
    assert!(b.record_verified(id, 3, uid(46), NOW + 5, false).is_err());
    let package = b.export(id, 1).unwrap();
    let text = std::str::from_utf8(&package).unwrap();
    for n in [1, 44, 45, 701, 702] {
        assert!(!text.contains(&uid(n).to_string()));
    }
    assert!(
        !text.contains("verified")
            && !text.contains("contextRefs")
            && !text.contains("capabilityLockRefs")
    );
    let mut other = Book::default();
    other.import(&package, uid(5), NOW + 9).unwrap();
    assert!(other.import(&package, uid(5), NOW + 10).is_err());
    let imported = other.preview(uid(5), 1, &args("下周"), true).unwrap();
    assert!(imported.requires_rebind);
    assert_eq!(
        other.view(NOW + 12)["items"][0]["revisions"][0]["completedRuns"],
        0
    );
    let mut new = method();
    new["contextRefs"] = json!([uid(901)]);
    other
        .apply(changes(uid(5), 1, new.clone()), NOW + 10)
        .unwrap();
    assert!(
        other
            .preview(uid(5), 2, &args("下周"), true)
            .unwrap()
            .requires_rebind
    );
    new["capabilityLockRefs"] = json!([uid(902)]);
    other.apply(changes(uid(5), 2, new), NOW + 11).unwrap();
    let preview = other.preview(uid(5), 3, &args("下周"), false).unwrap();
    assert!(!preview.requires_rebind);
    assert_eq!(preview.context_refs, [uid(901)]);
    assert_eq!(preview.capability_lock_refs, [uid(902)]);
    assert!(!serde_json::to_string(&preview)
        .unwrap()
        .contains(&uid(902).to_string()));
}

#[test]
fn pure_text_share_works_offline_and_imports_are_closed_to_unknown_fields() {
    let b = sample();
    let bytes = b.export(uid(1), 1).unwrap();
    let mut other = Book::default();
    other.import(&bytes, uid(2), NOW).unwrap();
    assert!(
        !other
            .preview(uid(2), 1, &args("今天"), false)
            .unwrap()
            .requires_rebind
    );
    let before = other.view(NOW);
    for field in [
        "accountId",
        "session",
        "sourcePath",
        "teamId",
        "capabilityLockRefs",
        "contextRefs",
        "granted",
        "verified",
    ] {
        let mut pack: Value = serde_json::from_slice(&bytes).unwrap();
        pack["content"][field] = json!("forbidden");
        assert!(other
            .import(&serde_json::to_vec(&pack).unwrap(), uid(3), NOW)
            .is_err());
    }
    let mut pack: Value = serde_json::from_slice(&bytes).unwrap();
    pack["ownership"] = json!("org/disallowed");
    assert!(other
        .import(&serde_json::to_vec(&pack).unwrap(), uid(3), NOW)
        .is_err());
    assert_eq!(before, other.view(NOW));
}

#[test]
fn safety_scan_covers_the_whole_share_and_rejects_secret_after_substitution() {
    let mut b = sample();
    for unsafe_value in [
        "password=synthetic",
        "Authorization: fake",
        "sk-synthetic-1234567890",
    ] {
        let mut body = method();
        body["checklist"] = json!([unsafe_value]);
        assert!(matches!(
            b.apply(changes(uid(2), 0, body), NOW),
            Err(Error::Unsafe)
        ));
    }
    for path in [
        "/Users/Example/Documents/plan.md",
        r"C:\Users\Example\plan.md",
        "tester@example.invalid",
        "账号：1234567",
        "https://example.invalid/docs",
    ] {
        let mut body = method();
        body["title"] = json!(path);
        let mut local = Book::default();
        local.apply(changes(uid(2), 0, body), NOW).unwrap();
        assert_eq!(local.export(uid(2), 1), Err(Error::Unsafe));
    }
    let mut body = method();
    body["steps"] = json!(["api_{{日期}}"]);
    b.apply(changes(uid(2), 0, body), NOW).unwrap();
    assert!(matches!(
        b.preview(uid(2), 1, &args("key=synthetic"), false),
        Err(Error::Unsafe)
    ));
}

#[test]
fn verified_runs_are_global_once_pinned_and_sample_free() {
    let mut b = sample();
    b.apply(changes(uid(2), 0, method()), NOW).unwrap();
    b.record_verified(uid(1), 1, uid(20), NOW, true).unwrap();
    b.record_verified(uid(1), 1, uid(21), NOW, false).unwrap();
    b.record_verified(uid(1), 1, uid(21), NOW + 1, false)
        .unwrap();
    assert!(b
        .record_verified(uid(2), 1, uid(21), NOW + 2, false)
        .is_err());
    b.apply(changes(uid(1), 1, method()), NOW + 1).unwrap();
    b.record_verified(uid(1), 1, uid(22), NOW + 2, false)
        .unwrap();
    let v = b.view(NOW + 3);
    assert_eq!(v["items"][0]["revisions"][0]["completedRuns"], 2);
    assert_eq!(v["items"][0]["revisions"][1]["completedRuns"], 0);
    assert_eq!(v["items"][1]["revisions"][0]["completedRuns"], 0);
}

#[test]
fn seven_day_window_counts_one_person_only_and_excludes_unrelated_work() {
    let mut b = sample();
    b.apply(changes(uid(2), 0, method()), NOW).unwrap();
    b.apply(changes(uid(3), 0, instruction("{{正文}}")), NOW)
        .unwrap();
    b.record_verified(uid(3), 1, uid(10), NOW, false).unwrap();
    b.record_verified(uid(1), 1, uid(11), NOW + 1, true)
        .unwrap();
    b.record_verified(uid(1), 1, uid(12), NOW + 2, false)
        .unwrap();
    b.record_verified(uid(2), 1, uid(13), NOW + 3, false)
        .unwrap();
    b.record_verified(uid(1), 1, uid(14), NOW + WEEK + 3, false)
        .unwrap();
    let early = b.view(NOW + WEEK + 1);
    assert_eq!(early["reuse"]["eligibleUsers"], 0);
    assert!(early["reuse"]["rate"].is_null());
    let mature = b.view(NOW + WEEK + 3);
    assert_eq!(mature["reuse"]["eligibleUsers"], 1);
    assert_eq!(mature["reuse"]["reusedUsers"], 0);
    assert_eq!(mature["reuse"]["pauseTemplateExpansion"], true);
    b.apply(changes(uid(1), 1, method()), NOW + 4).unwrap();
    b.record_verified(uid(1), 2, uid(15), NOW + WEEK + 2, false)
        .unwrap();
    let again = b.view(NOW + WEEK + 4);
    assert_eq!(again["reuse"]["eligibleUsers"], 1);
    assert_eq!(again["reuse"]["reusedUsers"], 1);
    assert_eq!(again["reuse"]["pauseTemplateExpansion"], false);
}

#[test]
fn samples_never_carry_local_resource_or_permission_handles() {
    let mut b = Book::default();
    b.apply(changes(uid(1), 0, bound()), NOW).unwrap();
    let sample = b.preview(uid(1), 1, &args("周一"), true).unwrap();
    assert!(sample.context_refs.is_empty() && sample.capability_lock_refs.is_empty());
    let actual = b.preview(uid(1), 1, &args("周一"), false).unwrap();
    assert_eq!(actual.context_refs, [uid(701)]);
    assert_eq!(actual.capability_lock_refs, [uid(702)]);
}

#[test]
fn local_paths_account_locators_and_transcripts_in_allowed_fields_block_both_directions() {
    let original = sample().export(uid(1), 1).unwrap();
    for value in [
        r#"{"role":"user","content":"private transcript"}"#,
        r#"{"accountId":"private-account"}"#,
        "account ID: fixture",
        "用户ID：fixture",
        "账号标识：样例甲",
        "项目代号：松针计划",
        "用户标识符=测试",
        "会话代码：测试",
        "project code: example",
        "account identifier=example",
        "项目路径：/tmp",
        r"%USERPROFILE%\Documents\report",
        "file:///tmp/report",
        r"\\share\private",
        "访谈记录 /Users/fixture/notes",
    ] {
        let mut b = Book::default();
        let mut body = method();
        body["checklist"][0] = json!(value);
        b.apply(changes(uid(1), 0, body), NOW).unwrap();
        assert_eq!(b.export(uid(1), 1).err(), Some(Error::Unsafe));
        let mut imported: Value = serde_json::from_slice(&original).unwrap();
        imported["content"]["checklist"][0] = json!(value);
        assert_eq!(
            b.import(&serde_json::to_vec(&imported).unwrap(), uid(2), NOW)
                .err(),
            Some(Error::Unsafe)
        );
        assert_eq!(b.view(NOW)["items"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn legal_offline_history_remains_exportable_after_json_escaping() {
    let mut b = Book::default();
    let huge = instruction(&format!("{} {{{{正文}}}}", "\"".repeat(40_000)));
    b.apply(changes(uid(1), 0, huge), NOW).unwrap();
    b.apply(changes(uid(1), 1, instruction("改写 {{正文}}")), NOW + 1)
        .unwrap();
    let share = b.export(uid(1), 1).unwrap();
    b.import(&share, uid(2), NOW + 2).unwrap();
    let vars = BTreeMap::from([("正文".into(), "摘要".into())]);
    assert_eq!(
        b.preview(uid(1), 1, &vars, false).unwrap().text,
        b.preview(uid(2), 1, &vars, false).unwrap().text
    );
}

#[test]
fn unknown_historical_pin_cannot_create_a_second_verified_completion() {
    let mut b = sample();
    b.record_verified(uid(1), 1, uid(31), NOW, false).unwrap();
    let mut raw = serde_json::to_value(b).unwrap();
    raw["completed"][uid(32).to_string()] = json!({"id":uid(1),"revision":999,"at_ms":NOW+1});
    if let Ok(restored) = serde_json::from_value::<Book>(raw) {
        assert_eq!(restored.view(NOW + WEEK)["reuse"]["reusedUsers"], 0);
    }
}

#[test]
fn loading_corrupt_content_does_not_echo_it_and_changes_cannot_claim_authority() {
    let mut raw = serde_json::to_value(sample()).unwrap();
    raw["items"][uid(1).to_string()][0]["content"]["title"] = json!("api_key=synthetic");
    assert!(serde_json::from_value::<Book>(raw).is_err());
    let mut change = json!({"op":"save","id":uid(1),"expectedRevision":1,"content":method()});
    change["content"]["owner"] = json!("org/remote");
    assert!(from_value::<Change>(change).is_err());
}

#[test]
fn sample_weekly_report_accepts_a_calendar_date_with_slashes() {
    assert!(sample()
        .preview(uid(1), 1, &args("2026/12/13"), true)
        .is_ok());
}

#[test]
fn partial_rebinding_cannot_supply_handles_or_be_counted_as_complete() {
    let mut b = Book::default();
    b.apply(changes(uid(1), 0, bound()), NOW).unwrap();
    let package = b.export(uid(1), 1).unwrap();
    b.import(&package, uid(2), NOW).unwrap();
    let mut partial = method();
    partial["contextRefs"] = json!([uid(801)]);
    b.apply(changes(uid(2), 1, partial), NOW).unwrap();
    let draft = b.preview(uid(2), 2, &args("今天"), false).unwrap();
    assert!(
        draft.requires_rebind
            && draft.context_refs.is_empty()
            && draft.capability_lock_refs.is_empty()
    );
    assert!(b.record_verified(uid(2), 2, uid(99), NOW, false).is_err());
    let mut other = method();
    other["capabilityLockRefs"] = json!([uid(802)]);
    b.apply(changes(uid(2), 2, other), NOW).unwrap();
    assert!(
        b.preview(uid(2), 3, &args("今天"), false)
            .unwrap()
            .requires_rebind
    );
}

#[test]
fn methods516_package_rejects_unrenderable_values_and_private_labels() {
    for (field, test) in [
        ("shortcutTag", "\u{feff}"),
        ("template", "账号名称：样例甲"),
        ("template", "验证码：000000"),
    ] {
        let mut content = json!({"kind":"instruction","title":"概括","template":"摘要","inputs":[],"shortcutTag":"简写"});
        content[field] = json!(test);
        let pkg = json!({"format":"fyagent-method-v1","content":content});
        let mut book = Book::default();
        assert!(
            book.import(&serde_json::to_vec(&pkg).unwrap(), uid(1), NOW)
                .is_err(),
            "should refuse {field}"
        );
        assert!(book.items.is_empty());
    }
}
