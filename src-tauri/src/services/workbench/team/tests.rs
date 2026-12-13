use super::super::tests::{main_focus, workspace};
use super::*;
use crate::config::TestHomeGuard;
use ring::signature::{Ed25519KeyPair, KeyPair};
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn signed(
    seed: u8,
    org: Uuid,
    generation: u64,
    expires: u64,
    revoked: bool,
    blocked: bool,
) -> Vec<u8> {
    let pair = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
    let mut body = json!({"schema":1,"organizationId":org,"generation":generation,"issuedAtMs":now()-120_000,"expiresAtMs":expires,"revoked":revoked,"rules":[],"bans":[]});
    if !revoked {
        body["rules"] =
            json!([{"id":Uuid::new_v4(),"key":"保密","text":"勿包含姓名","required":true}]);
        if blocked {
            body["bans"] = json!([{"kind":"external","target":null,"tool":null}]);
        }
    }
    let content = body.to_string();
    let sig = pair.sign(&[verified::DOMAIN, content.as_bytes()].concat());
    serde_json::to_vec(&json!({"publicKey":hex(pair.public_key().as_ref()),"signature":hex(sig.as_ref()),"content":content})).unwrap()
}
fn review(w: &Workspace, host: &Host, b: &[u8]) -> Result<Accept> {
    let p = w.preview_bytes(host, &main_focus(), b, now())?;
    Ok(Accept {
        token: serde_json::from_value(p["token"].clone()).unwrap(),
        fingerprint: p["proposed"]["fingerprint"].as_str().unwrap().into(),
    })
}
fn apply(w: &Workspace, host: &Host, b: &[u8]) -> Result<Value> {
    w.accept_team(host, main_focus(), review(w, host, b)?)
}
#[test]
#[serial_test::serial]
fn team516_verified_import_is_not_an_execution_grant() {
    let tmp = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(tmp.path());
    let w = workspace("https://primary.invalid");
    let host = Host::default();
    let org = Uuid::new_v4();
    let expires = now() + 60000;
    let active = signed(1, org, 1, expires, false, false);
    let mut wrong = review(&w, &host, &active).unwrap();
    let token = wrong.token;
    let right = std::mem::replace(&mut wrong.fingerprint, "0".repeat(64));
    assert!(w.accept_team(&host, main_focus(), wrong).is_err());
    assert!(w
        .accept_team(
            &host,
            main_focus(),
            Accept {
                token,
                fingerprint: right
            }
        )
        .is_err());
    assert_eq!(w.read_team().unwrap()["state"], "none");
    let mut tampered: Value = serde_json::from_slice(&active).unwrap();
    tampered["content"] = json!(format!("{} ", tampered["content"].as_str().unwrap()));
    assert!(review(&w, &host, &serde_json::to_vec(&tampered).unwrap()).is_err());
    assert_eq!(apply(&w, &host, &active).unwrap()["state"], "active");
    for bytes in [
        active,
        signed(1, org, 2, now() - 2000, false, false),
        signed(2, org, 2, expires, false, false),
        signed(1, Uuid::new_v4(), 2, expires, false, false),
    ] {
        assert!(review(&w, &host, &bytes).is_err());
    }
    let source = w.source().unwrap().unwrap().revision;
    let ctx=w.inspect_context(serde_json::from_value(json!({"promptText":"简写","sourceRevision":source,"excludedIds":[],"preferProject":[]})).unwrap()).unwrap();
    assert_eq!(ctx["memories"][0]["scope"], "team");
    assert_eq!(ctx["memories"][0]["required"], true);
    assert_eq!(
        apply(&w, &host, &signed(1, org, 2, expires, false, true)).unwrap()["state"],
        "active"
    );
    assert!(w.source().is_err() || w.source().unwrap().is_none());
}
#[test]
#[serial_test::serial]
fn team516_offline_expiry_restart_and_interrupted_local_revoke_preserve_personal_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(tmp.path());
    let w = workspace("https://primary.invalid");
    let host = Host::default();
    memory::tests::add(&w, "personal", "偏好清晰");
    w.update_methods(main_focus(),serde_json::from_value(json!({"op":"save","id":Uuid::new_v4(),"expectedRevision":0,"content":{"kind":"instruction","title":"简写","inputs":["正文"],"template":"简写 {{正文}}","shortcutTag":"简写"}})).unwrap()).unwrap();
    let personal = w.personal_revisions().unwrap();
    let data = || {
        (
            serde_json::to_vec(&w.load_memory().unwrap().library).unwrap(),
            serde_json::to_vec(&w.book().unwrap().value).unwrap(),
        )
    };
    let before = data();
    let org = Uuid::new_v4();
    let expires = now() + 60000;
    let active = signed(3, org, 1, expires, false, false);
    apply(&w, &host, &active).unwrap();
    let after = Workspace::open(w.db.clone()).unwrap();
    let view = after.team_at(expires).unwrap();
    assert_eq!(view["state"], "expired");
    assert_eq!(view["rules"], json!([]));
    assert!(review(&after, &host, &active).is_err());
    apply(
        &after,
        &host,
        &signed(3, org, 2, expires + 60000, false, false),
    )
    .unwrap();
    let pending = after.authority().unwrap();
    let mut head = pending.value.unwrap();
    head.state = State::Pending;
    head.generation += 1;
    store::write(&after.team_key(), pending.stamp, &Some(&head), || true).unwrap();
    let restarted = Workspace::open(w.db.clone()).unwrap();
    assert_eq!(restarted.read_team().unwrap()["state"], "revoked");
    assert!(store::read::<Option<Envelope>>(&head.path(&w))
        .unwrap()
        .value
        .is_none());
    assert!(review(
        &w,
        &host,
        &signed(3, org, 4, expires + 120000, false, false)
    )
    .is_err());
    assert_eq!(personal, w.personal_revisions().unwrap());
    assert_eq!(before, data());
}

// Independently generated with Node's Ed25519 implementation. The fixed
// instant is inside the signed interval, not a bypass of expiry checking.
#[test]
#[serial_test::serial]
fn team516_independent_wire_import_and_signed_revocation() {
    let tmp = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(tmp.path());
    let w = workspace("https://primary.invalid");
    let host = Host::default();
    let fixtures: Value = serde_json::from_str(include_str!("tests/interop.json")).unwrap();
    let fingerprint = "00f8ab4591b0ac2dd4603d9dc4bf811901dbdd889e398bdc5a65919271fff55e";
    let preview = |name: &str| {
        let path = tmp.path().join(format!("{name}.json"));
        std::fs::write(&path, serde_json::to_vec(&fixtures[name]).unwrap()).unwrap();
        w.preview_team(&host, main_focus(), &path)
    };
    let install = |name: &str| {
        let p = preview(name).unwrap();
        assert_eq!(p["firstTrust"], name == "active");
        assert_eq!(p["proposed"]["fingerprint"], fingerprint);
        let token = serde_json::from_value(p["token"].clone()).unwrap();
        w.accept_team(
            &host,
            main_focus(),
            Accept {
                token,
                fingerprint: fingerprint.into(),
            },
        )
        .unwrap()
    };
    with_clock(1_797_145_760_000, || {
        assert_eq!(install("active")["generation"], 1);
        assert!(w.source().unwrap().is_none());
        for name in ["expired", "tampered", "replacement-key"] {
            assert!(preview(name).is_err(), "{name}");
            assert_eq!(w.read_team().unwrap()["generation"], 1);
        }
        assert_eq!(install("update")["generation"], 2);
        assert!(preview("active").is_err());
        assert_eq!(install("revoke")["state"], "revoked");
        assert!(preview("update").is_err());
    });
}

#[test]
#[serial_test::serial]
fn team516_manual_revoke_requires_current_generation_and_consent() {
    let tmp = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(tmp.path());
    let w = workspace("https://primary.invalid");
    let host = Host::default();
    let org = Uuid::new_v4();
    apply(&w, &host, &signed(7, org, 5, now() + 60000, false, false)).unwrap();
    let revoke = |generation, explicit_consent| {
        w.revoke_team(
            main_focus(),
            Revoke {
                organization_id: org,
                generation,
                explicit_consent,
            },
        )
    };
    assert!(revoke(5, false).is_err());
    assert!(revoke(4, true).is_err());
    let retired = revoke(5, true).unwrap();
    assert_eq!(retired["generation"], 6);
    assert_eq!(retired["state"], "revoked");
    assert!(retired["rules"].as_array().unwrap().is_empty());
    assert!(revoke(5, true).is_err());
    assert!(w.team_policy().unwrap().lease().is_none());
}
#[test]
#[serial_test::serial]
fn team516_new_organization_requires_fresh_trust_and_never_reopens_an_old_lease() {
    let tmp = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(tmp.path());
    let w = workspace("https://primary.invalid");
    let host = Host::default();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let package = |seed, org, n| signed(seed, org, n, now() + 60000, false, false);
    let revoke = |organization_id| {
        w.revoke_team(
            main_focus(),
            Revoke {
                organization_id,
                generation: 1,
                explicit_consent: true,
            },
        )
    };
    apply(&w, &host, &package(1, a, 1)).unwrap();
    assert!(review(&w, &host, &package(2, b, 1)).is_err());
    revoke(a).unwrap();
    let next = package(2, b, 1);
    let preview = w.preview_bytes(&host, &main_focus(), &next, now()).unwrap();
    assert_eq!(preview["firstTrust"], true);
    apply(&w, &host, &next).unwrap();
    revoke(b).unwrap();
    assert!(review(&w, &host, &package(1, a, 3)).is_err());
    assert!(review(&w, &host, &package(3, a, 4)).is_err());
}
#[test]
#[serial_test::serial]
fn team516_missing_publication_is_disabled_and_has_an_explicit_exit() {
    let tmp = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(tmp.path());
    let w = workspace("https://primary.invalid");
    let org = Uuid::new_v4();
    apply(
        &w,
        &Host::default(),
        &signed(1, org, 1, now() + 60000, false, false),
    )
    .unwrap();
    let head = w.authority().unwrap().value.unwrap();
    let path = head.path(&w);
    let previous = store::read::<Option<Envelope>>(&path).unwrap();
    store::write(&path, previous.stamp, &None::<Envelope>, || true).unwrap();
    assert!(w.team_policy().is_err());
    let view = w.read_team().unwrap();
    assert_eq!(view["state"], "pending");
    assert_ne!(view["drift"], "none");
    let done = w
        .revoke_team(
            main_focus(),
            Revoke {
                organization_id: org,
                generation: 1,
                explicit_consent: true,
            },
        )
        .unwrap();
    assert_eq!(done["state"], "revoked");
}
#[test]
#[serial_test::serial]
fn team516_observed_expiry_survives_a_clock_reversal_without_opening_the_team_page() {
    let tmp = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(tmp.path());
    let w = workspace("https://primary.invalid");
    let host = Host::default();
    let expires = now() + 60000;
    apply(
        &w,
        &host,
        &signed(6, Uuid::new_v4(), 1, expires, false, false),
    )
    .unwrap();
    with_clock(expires + 1, || assert!(w.source().is_err()));
    assert!(Workspace::open(w.db.clone())
        .unwrap()
        .team_policy()
        .is_err());
    assert_eq!(w.read_team().unwrap()["state"], "expired");
}
#[test]
#[serial_test::serial]
fn team516_missing_authority_is_not_an_unmanaged_profile() {
    let tmp = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(tmp.path());
    let w = workspace("https://primary.invalid");
    let sealed = serde_json::from_slice::<Envelope>(&signed(
        5,
        Uuid::new_v4(),
        1,
        now() + 60000,
        false,
        true,
    ))
    .unwrap();
    let h = Head::new(&sealed, &sealed.verify().unwrap()).unwrap();
    store::write(&h.path(&w), None, &Some(sealed), || true).unwrap();
    assert!(w.team_policy().is_err());
    assert!(w.read_team().is_err());
}
#[test]
#[serial_test::serial]
fn team516_published_rule_ids_do_not_alias_personal_memory_ids() {
    let tmp = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(tmp.path());
    let w = workspace("https://primary.invalid");
    let item = memory::tests::add(&w, "personal", "请使用简洁的语言")["items"][0]["id"].clone();
    let mut env: Envelope =
        serde_json::from_slice(&signed(2, Uuid::new_v4(), 1, now() + 60000, false, false)).unwrap();
    let mut p: Value = serde_json::from_str(&env.content).unwrap();
    p["rules"][0]["id"] = item;
    env.content = p.to_string();
    let pair = Ed25519KeyPair::from_seed_unchecked(&[2; 32]).unwrap();
    env.signature = hex(pair
        .sign(&[verified::DOMAIN, env.content.as_bytes()].concat())
        .as_ref());
    apply(&w, &Host::default(), &serde_json::to_vec(&env).unwrap()).unwrap();
    let source = w.source().unwrap().unwrap().revision;
    let ctx=w.inspect_context(serde_json::from_value(json!({"promptText":"整理","sourceRevision":source,"excludedIds":[],"preferProject":[]})).unwrap()).unwrap();
    assert_eq!(ctx["memories"].as_array().unwrap().len(), 2);
    assert_ne!(ctx["memories"][0]["id"], ctx["memories"][1]["id"]);
}
#[test]
#[serial_test::serial]
fn team516_explicit_revoke_during_expiry_cleanup_must_retire_the_organization() {
    let tmp = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(tmp.path());
    let w = workspace("https://primary.invalid");
    let org = Uuid::new_v4();
    let host = Host::default();
    apply(&w, &host, &signed(2, org, 1, now() + 60000, false, false)).unwrap();
    let before = w.authority().unwrap();
    let mut head = before.value.unwrap();
    head.state = State::Pending;
    head.expired = true;
    store::write(&w.team_key(), before.stamp, &Some(&head), || true).unwrap();
    let result = w
        .revoke_team(
            main_focus(),
            Revoke {
                organization_id: org,
                generation: 1,
                explicit_consent: true,
            },
        )
        .unwrap();
    assert_eq!(result["state"], "revoked");
    assert_eq!(result["generation"], 2);
    assert!(review(&w, &host, &signed(2, org, 3, now() + 120000, false, false)).is_err());
}
