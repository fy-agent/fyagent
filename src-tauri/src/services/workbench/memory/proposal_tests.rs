use super::{tests::apply, *};
use crate::{
    config::TestHomeGuard,
    services::workbench::{
        delivery,
        tests::{main_focus, server, workspace},
    },
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn adopted_proposal_reaches_only_the_reviewed_request_and_can_be_withdrawn() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let (url, mut seen) = server().await;
    let w = workspace(&url);
    let source = w.source().unwrap().unwrap().selection().revision;
    let prompt = "根据材料写一份招商方案。";
    let inspect = |text: &str| {
        w.inspect_context(
            serde_json::from_value(json!({
                "promptText":text, "sourceRevision":source, "excludedIds":[], "preferProject":[]
            }))
            .unwrap(),
        )
        .unwrap()
    };
    let submit = |view: &Value| {
        w.submit(
            main_focus(),
            Submission {
                request_id: Uuid::new_v4(),
                explicit_user_dispatch: true,
                interactive_at_ms: now(),
                source_revision: source.clone(),
                prompt_text: prompt.to_string(),
                environment: delivery::Environment::Ready,
                context: serde_json::from_value(
                    json!({"digest":view["digest"],"excludedIds":[],"preferProject":[]}),
                )
                .unwrap(),
            },
        )
    };
    let note = apply(
        &w,
        json!({"kind":"capture","text":"以后开头先告诉我建不建议合作"}),
    );
    let draft = &note["captures"][0];
    assert_eq!(draft["proposal"], "lead");
    assert_eq!(inspect(prompt)["memories"], json!([]));
    let mut change = json!({"kind":"adoptProposal","id":draft["id"],"version":draft["version"],
        "proposalSource":draft["proposalSource"],"proposal":"check"});
    let reject = |request: &Value| {
        assert!(w
            .edit_memory(
                serde_json::from_value(
                    json!({"expectedRevision":note["revision"],"change":request})
                )
                .unwrap()
            )
            .is_err());
        assert_eq!(w.memory().unwrap(), note);
    };
    reject(&change);
    change["proposal"] = json!("lead");
    change["proposalSource"] = json!("another");
    reject(&change);
    change["proposalSource"] = draft["proposalSource"].clone();
    let accepted = apply(&w, change);
    assert_eq!(accepted["captures"], json!([]));
    let item = &accepted["items"][0];
    assert_eq!(item["allowedAgents"], json!(["codex"]));
    assert_eq!(item["proposal"], "lead");
    assert_eq!(item["text"], Proposal::Lead.text());
    assert_eq!(
        inspect("这次不要沿用偏好，根据材料写一份招商方案。")["memories"],
        json!([])
    );
    assert_eq!(inspect("改一下招商方案会议时间")["memories"], json!([]));
    let approved = inspect(prompt);
    assert_eq!(approved["memories"][0]["text"], Proposal::Lead.text());
    submit(&approved).unwrap();
    let body = seen.try_recv().unwrap();
    assert_eq!(body["input"], prompt);
    assert_eq!(body["instructions"], Proposal::Lead.text());
    assert!(!body.to_string().contains("以后开头先告诉我"));
    let paused = apply(
        &w,
        json!({"kind":"pause","id":item["id"],"version":item["version"],"paused":true}),
    );
    assert_eq!(inspect(prompt)["memories"], json!([]));
    let resumed = apply(
        &w,
        json!({"kind":"pause","id":item["id"],"version":paused["items"][0]["version"],"paused":false}),
    );
    let old = inspect(prompt);
    assert_eq!(old["memories"][0]["text"], Proposal::Lead.text());
    apply(
        &w,
        json!({"kind":"withdraw","id":item["id"],"version":resumed["items"][0]["version"]}),
    );
    assert!(submit(&old).is_err());
    assert!(seen.try_recv().is_err());
    let fresh = inspect(prompt);
    assert_eq!(fresh["memories"], json!([]));
    submit(&fresh).unwrap();
    assert!(seen
        .try_recv()
        .unwrap()
        .get("instructions")
        .is_none_or(Value::is_null));
}

#[test]
#[serial_test::serial]
fn three_verified_tasks_share_one_review_card_and_cannot_expand_to_all_projects() {
    use crate::codex_experience::{Scope, Submission as Verified};
    use sha2::{Digest, Sha256};
    let root = tempfile::tempdir().unwrap();
    let _guard = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let source = w.source().unwrap().unwrap().selection();
    let project = w.id.to_string();
    let scope = Scope {
        desktop_user: "desktop",
        account: &source.source_id,
        project: &project,
        directory: "/fixture",
        work_kind: "proposal",
        task: "one",
        thread: "thread",
        turn: "turn",
        grant_epoch: 1,
    };
    let correct = |task: &str, msg: &str| {
        w.record_correction(
            w.load_memory().unwrap(),
            &Scope { task, ..scope },
            msg,
            now() as i64,
            "把没有官方依据的优惠列出来",
            &source.revision,
        )
        .unwrap()
    };
    correct("one", "m1");
    correct("one", "follow-up");
    correct("two", "m1");
    correct("two", "m2");
    assert_eq!(w.memory().unwrap()["captures"], json!([]));
    correct("three", "m3");
    let snap = w.memory().unwrap();
    let draft = &snap["captures"][0];
    assert_eq!(draft["proposal"], "check");
    assert_eq!(draft["origin"], "conversation");
    let general = serde_json::from_value(json!({"expectedRevision":snap["revision"],"change":{
        "kind":"confirm","id":draft["id"],"version":1,"text":"泛化",
        "scope":"personal","allowedAgents":["codex"],"ruleKey":null,"expiresAtMs":null
    }}))
    .unwrap();
    assert!(w.edit_memory(general).is_err());
    use crate::codex_experience::{
        activation::Activation,
        health::DeliveryHealth,
        notice::{self, Context, Decision, Delivery},
    };
    let tenant = w.tenant.to_string();
    let ctx = Context {
        tenant: &tenant,
        revision: &source.revision,
        scope,
    };
    let healthy = DeliveryHealth::Healthy;
    assert_eq!(
        notice::dispatch(w.db.clone(), &ctx, false, healthy, |_| panic!()),
        Delivery::Quiet
    );
    let mut shown = None;
    assert_eq!(
        notice::dispatch(w.db.clone(), &ctx, true, healthy, |n| {
            assert_eq!(n.card.primary, "以后这样检查");
            shown = Some(n.primary.encode().unwrap());
            true
        }),
        Delivery::Delivered
    );
    assert_eq!(
        notice::dispatch(
            w.db.clone(),
            &ctx,
            true,
            DeliveryHealth::TargetOffline,
            |_| panic!()
        ),
        Delivery::Quiet
    );
    let click = Activation::parse(shown.as_deref().unwrap()).unwrap();
    let activate = |trusted: bool| notice::activate(w.db.clone(), &ctx, click, |_| trusted);
    assert_eq!(activate(false), Decision::Ignored);
    assert_eq!(activate(true), Decision::Adopted);
    assert_eq!(activate(true), Decision::Ignored);
    let accepted = w.memory().unwrap();
    assert_eq!(accepted["items"][0]["text"], Proposal::Check.text());
    // Synthetic host attestation exercises the real in-process native path.
    let run = |text: &str, verified: Scope<'_>, lookup: bool| {
        let event=serde_json::to_vec(&json!({
            "hook_event_name":"UserPromptSubmit","model":"fixture","permission_mode":"default",
            "prompt":text,"cwd":verified.directory,"session_id":verified.thread,"turn_id":verified.turn,"transcript_path":null
        })).unwrap();
        let proof = Some(Verified {
            tenant: &tenant,
            revision: &source.revision,
            scope: verified,
            current: verified,
            text_sha256: Sha256::digest(text.as_bytes()).into(),
            incoming: None,
        });
        if lookup {
            return json!(crate::codex_experience::lookup_for_workspace(
                w.db.clone(),
                &event,
                proof
            )
            .into_iter()
            .map(|row| row.quotation)
            .collect::<Vec<_>>());
        }
        crate::codex_experience::submit_for_workspace(w.db.clone(), &event, proof)
    };
    let request =
        |text: &str, account: &str, lookup: bool| run(text, Scope { account, ..scope }, lookup);
    let query = "我之前说过的优惠";
    for different in [
        Scope {
            directory: "/separate",
            ..scope
        },
        Scope {
            desktop_user: "other",
            ..scope
        },
        Scope {
            grant_epoch: 2,
            ..scope
        },
        Scope {
            work_kind: "meeting",
            ..scope
        },
    ] {
        assert_eq!(run(query, different, true), json!([]));
        assert_eq!(run("写一份招商方案", different, false), json!({}));
    }
    assert_eq!(
        request(query, scope.account, true),
        json!(["把没有官方依据的优惠列出来"])
    );
    assert_eq!(request(query, "other", true), json!([]));
    {
        use crate::settings;
        struct Restore(settings::AppSettings);
        impl Drop for Restore {
            fn drop(&mut self) {
                settings::replace_settings_in_memory_for_test(std::mem::take(&mut self.0));
            }
        }
        let _restore = Restore(settings::get_settings());
        let mut disabled = settings::get_settings();
        disabled.codex_experience_enabled = false;
        settings::replace_settings_in_memory_for_test(disabled);
        assert_eq!(request(query, scope.account, true), json!([]));
        assert_eq!(request("写一份招商方案", scope.account, false), json!({}));
        assert_eq!(w.memory().unwrap()["items"], accepted["items"]);
    }
    let prompt = "写一份招商方案";
    assert_eq!(
        request(prompt, scope.account, false)["hookSpecificOutput"]["additionalContext"],
        Proposal::Check.text()
    );
    assert_eq!(request(prompt, "other", false), json!({}));
    assert_eq!(
        request("这次不要沿用偏好，写一份招商方案", scope.account, false),
        json!({})
    );
    let item = &accepted["items"][0];
    apply(
        &w,
        json!({"kind":"withdraw","id":item["id"],"version":item["version"]}),
    );
    assert_eq!(request(prompt, scope.account, false), json!({}));
    assert_eq!(request(query, scope.account, true), json!([]));
    correct("three", "m3");
    assert_eq!(w.memory().unwrap()["captures"], json!([]));
}
