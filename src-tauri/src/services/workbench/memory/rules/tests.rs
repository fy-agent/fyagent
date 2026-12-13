use super::*;
use crate::{
    config::TestHomeGuard,
    services::workbench::{memory::tests::add, tests::workspace},
};
use std::fs;

fn request(w: &Workspace, id: &Value, file: &str) -> Select {
    let v = w.memory().unwrap();
    let item = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == *id)
        .unwrap();
    serde_json::from_value(json!({"expectedRevision":v["revision"],"itemId":id,"version":item["version"],"filename":file})).unwrap()
}
fn change(w: &Workspace, change: Value) -> Value {
    let v = w.memory().unwrap();
    w.edit_memory(
        serde_json::from_value(json!({"expectedRevision":v["revision"],"change":change})).unwrap(),
    )
    .unwrap()
}
fn confirm(w: &Workspace, plan: Plan, decision: Decision) -> Result<Value> {
    let token = plan.token;
    w.confirm_rules(plan, Confirm { token, decision })
}
fn bind(w: &Workspace, dir: &Path, id: &Value, file: &str) {
    let (p, v) = w.preview_rules(dir, request(w, id, file)).unwrap();
    assert_eq!(v["status"], "bind");
    assert_eq!(confirm(w, p, Decision::Bind).unwrap()["status"], "verified");
}
#[test]
#[serial_test::serial]
fn memory513_real_files_conflict_import_and_stale_overwrite_stop() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let repo = tempfile::tempdir().unwrap();
    let dir = repo.path();
    let path = dir.join("AGENTS.md");
    fs::write(&path, b"\xef\xbb\xbf# handmade\r\n").unwrap();
    let id = add(&w, "project", "原版规则")["items"][0]["id"].clone();
    let pick = |id: &Value| w.preview_rules(dir, request(&w, id, "AGENTS.md"));
    let (p, v) = pick(&id).unwrap();
    assert!(!v.to_string().contains("handmade"));
    let hand = "\u{feff}# handmade\r\n编辑器更改\r\n";
    fs::write(&path, hand).unwrap();
    assert!(matches!(confirm(&w, p, Decision::Bind), Err(Stale)));
    assert_eq!(fs::read(&path).unwrap(), hand.as_bytes());
    bind(&w, dir, &id, "AGENTS.md");
    let live = fs::read_to_string(&path).unwrap();
    assert!(live.starts_with(hand));
    let next = add(&w, "project", "修订版")["items"][1]["id"].clone();
    let external = live.replace("原版规则", "仓库侧修改");
    fs::write(&path, &external).unwrap();
    let (p, v) = pick(&next).unwrap();
    assert_eq!(v["status"], "conflict");
    assert!(confirm(&w, p, Decision::Sync).is_err());
    let (p, v) = pick(&id).unwrap();
    assert_eq!(v["status"], "import");
    assert_eq!(
        confirm(&w, p, Decision::Import).unwrap()["status"],
        "captured"
    );
    let v = w.memory().unwrap();
    assert_eq!(v["captures"][0]["text"], "仓库侧修改");
    assert_eq!(v["captures"][0]["origin"], "repository");
    assert_eq!(v["items"].as_array().unwrap().len(), 2);
    assert_eq!(fs::read_to_string(&path).unwrap(), external);
    fs::write(&path, live.replace("managed:end", "damaged")).unwrap();
    assert!(pick(&id).is_err());
    fs::write(&path, live.replace("原版规则", "API_KEY=synthetic-only")).unwrap();
    assert!(pick(&id).is_err());
    fs::write(&path, &live).unwrap();
    let (p, v) = pick(&next).unwrap();
    assert_eq!(v["status"], "update");
    confirm(&w, p, Decision::Sync).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        live.replace("原版规则", "修订版")
    );
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}
#[test]
#[serial_test::serial]
fn memory513_two_real_targets_narrow_disconnect_restart_retry() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let repo = tempfile::tempdir().unwrap();
    let dir = repo.path().join("project");
    let offline = repo.path().join("offline");
    fs::create_dir(&dir).unwrap();
    let a = dir.join("AGENTS.md");
    let c = dir.join("CLAUDE.md");
    fs::write(&a, b"no trailing newline").unwrap();
    fs::write(&c, b"# notes\r\n").unwrap();
    let id = add(&w, "project", "先说结论")["items"][0]["id"].clone();
    for file in ["AGENTS.md", "CLAUDE.md"] {
        bind(&w, &dir, &id, file);
    }
    let current = fs::read(&a).unwrap();
    let v = change(
        &w,
        json!({"kind":"narrow","id":id,"version":w.memory().unwrap()["items"][0]["version"],"allowedAgents":["codex"]}),
    );
    assert_eq!(v["cleanupPending"], 0);
    assert_eq!(fs::read(&a).unwrap(), current);
    assert_eq!(fs::read(&c).unwrap(), b"# notes\r\n");
    assert!(w
        .preview_rules(&dir, request(&w, &id, "CLAUDE.md"))
        .is_err());
    fs::rename(&dir, &offline).unwrap();
    let after = change(
        &w,
        json!({"kind":"withdraw","id":id,"version":v["items"][0]["version"]}),
    );
    assert_eq!(after["cleanupPending"], 1);
    let targets = after["cleanupTargets"].as_array().unwrap();
    assert_eq!(targets.len(), 2);
    for name in ["AGENTS.md", "CLAUDE.md"] {
        let receipt = targets.iter().find(|r| r["filename"] == name).unwrap();
        assert_eq!(receipt["status"], "offline");
    }
    assert!(!after.to_string().contains(repo.path().to_str().unwrap()));
    assert!(after["items"].as_array().unwrap().is_empty());
    let reopened = Workspace::open(w.db.clone()).unwrap();
    assert_eq!(reopened.memory().unwrap(), after);
    assert!(!dir.exists());
    fs::rename(&offline, &dir).unwrap();
    let edited = String::from_utf8(current.clone())
        .unwrap()
        .replace("先说结论", "外部变更");
    fs::write(&a, &edited).unwrap();
    assert_eq!(
        change(&reopened, json!({"kind":"retryCleanup"}))["cleanupPending"],
        1
    );
    assert_eq!(fs::read_to_string(&a).unwrap(), edited);
    fs::write(&a, &current).unwrap();
    assert_eq!(
        change(&reopened, json!({"kind":"retryCleanup"}))["cleanupPending"],
        0
    );
    assert_eq!(fs::read(&a).unwrap(), b"no trailing newline");
    fs::write(&a, &current).unwrap();
    let same_db = Workspace::open(w.db.clone()).unwrap();
    assert_eq!(same_db.memory().unwrap()["cleanupPending"], 1);
    let retry = change(&same_db, json!({"kind":"retryCleanup"}));
    assert_eq!(retry["cleanupPending"], 0);
    assert!(
        fs::read(&a).unwrap() == b"no trailing newline",
        "old block restored on same database"
    );
    fs::write(&a, &current).unwrap();
    fs::write(&a, &current).unwrap();
    same_db.resume_cleanup().unwrap();
    assert!(fs::read(&a).unwrap() == b"no trailing newline");
    fs::write(&a, &current).unwrap();
    let restored = workspace("https://primary.invalid");
    assert_eq!(
        change(&restored, json!({"kind":"retryCleanup"}))["cleanupPending"],
        0
    );
    assert_eq!(fs::read(&a).unwrap(), b"no trailing newline");
    assert_eq!(restored.memory().unwrap()["items"], json!([]));
    assert_eq!(fs::read(&c).unwrap(), b"# notes\r\n");
}
#[test]
#[serial_test::serial]
fn memory513_pause_removes_the_managed_block_and_resume_needs_new_consent() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let repo = tempfile::tempdir().unwrap();
    let dir = repo.path();
    let path = dir.join("AGENTS.md");
    let id = add(&w, "project", "项目文档")["items"][0]["id"].clone();
    let (p, _) = w.preview_rules(dir, request(&w, &id, "AGENTS.md")).unwrap();
    let (old, _) = w.preview_rules(dir, request(&w, &id, "AGENTS.md")).unwrap();
    confirm(&w, p, Decision::Bind).unwrap();
    assert!(matches!(confirm(&w, old, Decision::Bind), Err(Stale)));
    let pause = |paused| {
        change(
            &w,
            json!({"kind":"pause","id":id,"version":w.memory().unwrap()["items"][0]["version"],"paused":paused}),
        )
    };
    assert_eq!(pause(true)["cleanupPending"], 0);
    assert!(fs::read(&path).unwrap().is_empty());
    assert!(w.preview_rules(dir, request(&w, &id, "AGENTS.md")).is_err());
    pause(false);
    assert!(fs::read(&path).unwrap().is_empty());
    bind(&w, dir, &id, "AGENTS.md");
    let original = fs::read(&path).unwrap();
    assert_eq!(w.memory().unwrap()["cleanupPending"], 0);
    let restored = workspace("https://primary.invalid");
    assert_eq!(
        change(&restored, json!({"kind":"retryCleanup"}))["cleanupPending"],
        0
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(restored.memory().unwrap()["cleanupPending"], 0);
}
#[test]
#[serial_test::serial]
fn memory513_crlf_normalization_must_not_strand_an_authorized_projection() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let repo = tempfile::tempdir().unwrap();
    let dir = repo.path();
    let path = dir.join("AGENTS.md");
    fs::write(&path, b"# hand\r\n").unwrap();
    let item = add(&w, "project", &("甲\n".repeat(1500) + "乙"))["items"][0].clone();
    let id = &item["id"];
    bind(&w, dir, id, "AGENTS.md");
    let v = change(
        &w,
        json!({"kind":"withdraw","id":id,"version":item["version"]}),
    );
    assert_eq!(v["cleanupPending"], 0);
    assert_eq!(fs::read(&path).unwrap(), b"# hand\r\n");
}
#[cfg(target_os = "macos")]
#[test]
#[serial_test::serial]
fn memory513_preserve_shared_project_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("AGENTS.md");
    fs::write(&path, b"hand\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o664)).unwrap();
    let item = add(&w, "project", "简洁")["items"][0].clone();
    bind(&w, dir.path(), &item["id"], "AGENTS.md");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o664
    );
    change(
        &w,
        json!({"kind":"withdraw","id":item["id"],"version":item["version"]}),
    );
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o664
    );
}

#[test]
#[serial_test::serial]
fn memory513_crash_before_publish_reclaims_only_the_exact_owned_stage() {
    simulate_crash(None);
}
#[test]
#[serial_test::serial]
fn memory513_before_first_byte_stage_is_recoverable() {
    simulate_crash(Some(0));
}
#[test]
#[serial_test::serial]
fn memory513_partial_stage_is_recoverable() {
    simulate_crash(Some(15));
}
fn simulate_crash(truncate: Option<u64>) {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("AGENTS.md");
    fs::write(&path, b"hand\n").unwrap();
    let other = dir.path().join("AGENTS.md.tmp.elsewhere");
    fs::write(&other, b"handmade").unwrap();
    let item = add(&w, "project", "临时规则")["items"][0].clone();
    let (p, _) = w
        .preview_rules(dir.path(), request(&w, &item["id"], "AGENTS.md"))
        .unwrap();
    let mut link = p.link;
    let key = link.stage_key(&w);
    let applied = p
        .plan
        .apply(Target::Agents, p.original.as_deref(), Consent::Bind)
        .unwrap();
    link.pending = Some(Body {
        item: p.select.item_id,
        text: String::from_utf8(applied.base.unwrap()).unwrap(),
    });
    let mut doc = w.load_memory().unwrap();
    doc.library.links.push(link);
    w.write_memory(&mut doc).unwrap();
    let (dest, _, _) = read(&path).unwrap();
    let stage = dest
        .stage_rules(&applied.next.unwrap(), |s| {
            store::write(&key, None, &Some(s), || w.active()).map(|_| ())
        })
        .unwrap();
    let temp = stage.tmp_path().to_owned();
    drop(stage);
    assert!(fs::read_to_string(&temp).unwrap().contains("临时规则"));
    if let Some(len) = truncate {
        fs::OpenOptions::new()
            .write(true)
            .open(&temp)
            .unwrap()
            .set_len(len)
            .unwrap();
    }
    let reopened = Workspace::open(w.db.clone()).unwrap();
    let v = change(
        &reopened,
        json!({"kind":"withdraw","id":item["id"],"version":item["version"]}),
    );
    assert_eq!(v["cleanupPending"], 0);
    assert!(!temp.exists());
    assert_eq!(fs::read(&path).unwrap(), b"hand\n");
    assert_eq!(fs::read(&other).unwrap(), b"handmade");
}

#[test]
#[serial_test::serial]
fn memory513_published_pending_file_moved_before_withdrawal_is_still_identifiable() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("AGENTS.md");
    let moved = dir.path().join("moved");
    fs::write(&path, b"notes\n").unwrap();
    let item = add(&w, "project", "一条临时规则")["items"][0].clone();
    let (p, _) = w
        .preview_rules(dir.path(), request(&w, &item["id"], "AGENTS.md"))
        .unwrap();
    let applied = p
        .plan
        .apply(Target::Agents, p.original.as_deref(), Consent::Bind)
        .unwrap();
    let mut link = p.link;
    link.pending = Some(Body {
        item: p.select.item_id,
        text: String::from_utf8(applied.base.unwrap()).unwrap(),
    });
    let mut doc = w.load_memory().unwrap();
    doc.library.links.push(link.clone());
    w.write_memory(&mut doc).unwrap();
    let (dest, _, _) = read(&path).unwrap();
    let next = applied.next.unwrap();
    link.publish(&w, dest, &next).unwrap();
    fs::rename(&path, &moved).unwrap();
    change(
        &w,
        json!({"kind":"withdraw","id":item["id"],"version":item["version"]}),
    );
    // A copy at the same location is not proof it was our publication.
    fs::write(&path, &next).unwrap();
    w.resume_cleanup().unwrap();
    assert!(fs::read(&path).unwrap() == next);
    assert_eq!(w.memory().unwrap()["cleanupPending"], 1);
    fs::remove_file(&path).unwrap();
    fs::rename(&moved, &path).unwrap();
    w.resume_cleanup().unwrap();
    assert!(fs::read(&path).unwrap() == b"notes\n");
    assert_eq!(w.memory().unwrap()["cleanupPending"], 0);
}
