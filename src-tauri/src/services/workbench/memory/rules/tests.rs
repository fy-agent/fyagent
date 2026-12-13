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

#[test]
#[serial_test::serial]
fn memory513_crlf_length_limits_import_convergence_and_overlimit_stop() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let repo = tempfile::tempdir().unwrap();
    let dir = repo.path();
    let path = dir.join("AGENTS.md");
    fs::write(&path, b"\xef\xbb\xbf# hand\r\n").unwrap();

    let first_lf = "甲\n".repeat(1999) + "乙丙";
    let other_lf = "丙\n".repeat(1999) + "丁戊";
    let edited_lf = "戊\n".repeat(1999) + "己庚";
    assert_eq!(first_lf.chars().count(), 4000);
    assert_eq!(edited_lf.chars().count(), 4000);
    let first_crlf = "甲\r\n".repeat(1999) + "乙丙";
    let edited_crlf = "戊\r\n".repeat(1999) + "己庚";

    let first = add(&w, "project", &first_lf)["items"][0].clone();
    let other = add(&w, "project", &other_lf)["items"][1].clone();
    bind(&w, dir, &first["id"], "AGENTS.md");
    let bound = fs::read_to_string(&path).unwrap();
    assert!(bound.starts_with("\u{feff}# hand\r\n"));
    assert!(bound.contains(&first_crlf));

    let edited = bound.replace(&first_crlf, &edited_crlf);
    fs::write(&path, &edited).unwrap();
    let (p, v) = w
        .preview_rules(dir, request(&w, &other["id"], "AGENTS.md"))
        .unwrap();
    assert_eq!(v["status"], "conflict");
    assert!(matches!(confirm(&w, p, Decision::Sync), Err(UnsafeInput)));
    assert_eq!(fs::read_to_string(&path).unwrap(), edited);

    let (p, v) = w
        .preview_rules(dir, request(&w, &first["id"], "AGENTS.md"))
        .unwrap();
    assert_eq!(v["status"], "import");
    assert_eq!(
        confirm(&w, p, Decision::Import).unwrap()["status"],
        "captured"
    );
    let cap = w.memory().unwrap()["captures"][0].clone();
    assert_eq!(cap["origin"], "repository");
    assert_eq!(cap["text"], edited_lf.as_str());
    assert_eq!(fs::read_to_string(&path).unwrap(), edited);

    let confirmed = change(
        &w,
        json!({
            "kind": "confirm",
            "id": cap["id"],
            "version": cap["version"],
            "text": cap["text"],
            "scope": "project",
            "allowedAgents": ["codex"],
            "expiresAtMs": null,
            "ruleKey": null
        }),
    );
    let imported = confirmed["items"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    let (p, v) = w
        .preview_rules(dir, request(&w, &imported["id"], "AGENTS.md"))
        .unwrap();
    assert_eq!(v["status"], "unchanged");
    assert_eq!(
        confirm(&w, p, Decision::Sync).unwrap()["status"],
        "verified"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), edited);

    let exact_utf16 = "\r\n".repeat(7999) + "甲乙";
    assert_eq!(exact_utf16.encode_utf16().count(), 16000);
    fs::write(&path, edited.replace(&edited_crlf, &exact_utf16)).unwrap();
    let (_, v) = w
        .preview_rules(dir, request(&w, &imported["id"], "AGENTS.md"))
        .unwrap();
    assert_eq!(v["status"], "import");

    let over_utf16 = "\r\n".repeat(8000) + "甲";
    assert_eq!(over_utf16.encode_utf16().count(), 16001);
    fs::write(&path, edited.replace(&edited_crlf, &over_utf16)).unwrap();
    assert!(matches!(
        w.preview_rules(dir, request(&w, &imported["id"], "AGENTS.md")),
        Err(TooLong)
    ));

    let over_logical = "甲\r\n".repeat(2000) + "乙";
    let too_long = edited.replace(&edited_crlf, &over_logical);
    fs::write(&path, &too_long).unwrap();
    assert!(matches!(
        w.preview_rules(dir, request(&w, &imported["id"], "AGENTS.md")),
        Err(TooLong)
    ));

    let after = change(
        &w,
        json!({"kind":"withdraw","id":imported["id"],"version":imported["version"]}),
    );
    assert_eq!(after["cleanupPending"], 1);
    assert_eq!(after["cleanupTargets"][0]["status"], "changed");
    assert_eq!(fs::read_to_string(&path).unwrap(), too_long);

    fs::write(&path, &edited).unwrap();
    let retried = change(&w, json!({"kind":"retryCleanup"}));
    assert_eq!(retried["cleanupPending"], 0);
    assert_eq!(fs::read(&path).unwrap(), b"\xef\xbb\xbf# hand\r\n");
}

#[cfg(target_os = "macos")]
#[test]
#[serial_test::serial]
fn memory513_permissions_preserved_on_update_and_guarded_when_unwritable() {
    use std::os::unix::fs::PermissionsExt;
    struct RestoreMode(PathBuf, u32);
    impl Drop for RestoreMode {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(self.1));
        }
    }

    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let repo = tempfile::tempdir().unwrap();

    let shared = repo.path().join("shared");
    fs::create_dir(&shared).unwrap();
    let path = shared.join("AGENTS.md");
    fs::write(&path, b"# team\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();

    let first = add(&w, "project", "规则甲")["items"][0].clone();
    let second = add(&w, "project", "规则乙")["items"][1].clone();
    bind(&w, &shared, &first["id"], "AGENTS.md");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o644
    );

    let (p, v) = w
        .preview_rules(&shared, request(&w, &second["id"], "AGENTS.md"))
        .unwrap();
    assert_eq!(v["status"], "update");
    assert_eq!(
        confirm(&w, p, Decision::Sync).unwrap()["status"],
        "verified"
    );
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o644
    );
    let bound = fs::read(&path).unwrap();
    assert!(bound.starts_with(b"# team\n"));

    let restore_shared = RestoreMode(shared.clone(), 0o755);
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o555)).unwrap();
    let after = change(
        &w,
        json!({"kind":"withdraw","id":second["id"],"version":second["version"]}),
    );
    assert_eq!(after["cleanupPending"], 1);
    assert_eq!(after["cleanupTargets"][0]["status"], "changed");
    assert_eq!(fs::read(&path).unwrap(), bound);
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o644
    );
    assert_eq!(fs::read_dir(&shared).unwrap().count(), 1);
    drop(restore_shared);

    let retried = change(&w, json!({"kind":"retryCleanup"}));
    assert_eq!(retried["cleanupPending"], 0);
    assert_eq!(fs::read(&path).unwrap(), b"# team\n");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o644
    );

    let readonly_dir = repo.path().join("readonly");
    fs::create_dir(&readonly_dir).unwrap();
    let readonly_file = readonly_dir.join("AGENTS.md");
    fs::write(&readonly_file, b"# locked\n").unwrap();
    let restore_ro_file = RestoreMode(readonly_file.clone(), 0o644);
    let restore_ro_dir = RestoreMode(readonly_dir.clone(), 0o755);
    fs::set_permissions(&readonly_file, fs::Permissions::from_mode(0o444)).unwrap();
    fs::set_permissions(&readonly_dir, fs::Permissions::from_mode(0o555)).unwrap();

    let (p, v) = w
        .preview_rules(&readonly_dir, request(&w, &first["id"], "AGENTS.md"))
        .unwrap();
    assert_eq!(v["status"], "bind");
    assert!(matches!(confirm(&w, p, Decision::Bind), Err(Stale)));
    assert_eq!(fs::read(&readonly_file).unwrap(), b"# locked\n");
    assert_eq!(
        fs::metadata(&readonly_file).unwrap().permissions().mode() & 0o777,
        0o444
    );
    assert_eq!(fs::read_dir(&readonly_dir).unwrap().count(), 1);
    assert_eq!(w.memory().unwrap()["cleanupPending"], 0);

    drop(restore_ro_dir);
    drop(restore_ro_file);
    bind(&w, &readonly_dir, &first["id"], "AGENTS.md");
    assert_eq!(
        fs::metadata(&readonly_file).unwrap().permissions().mode() & 0o777,
        0o644
    );

    let unreadable_dir = repo.path().join("unreadable");
    fs::create_dir(&unreadable_dir).unwrap();
    let unreadable = unreadable_dir.join("AGENTS.md");
    fs::write(&unreadable, b"# private hand\n").unwrap();
    let restore_unreadable = RestoreMode(unreadable.clone(), 0o644);
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
    assert!(matches!(
        w.preview_rules(&unreadable_dir, request(&w, &first["id"], "AGENTS.md")),
        Err(Storage)
    ));
    drop(restore_unreadable);
    assert_eq!(fs::read(&unreadable).unwrap(), b"# private hand\n");
}

#[test]
#[serial_test::serial]
fn memory513_restored_old_copy_surfaces_user_visible_cleanup_and_protects_new_bindings() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let repo = tempfile::tempdir().unwrap();
    let dir = repo.path().join("project");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("AGENTS.md");
    fs::write(&path, b"# hand v1\n").unwrap();

    let first = add(&w, "project", "旧规则")["items"][0].clone();
    bind(&w, &dir, &first["id"], "AGENTS.md");
    let old_copy = fs::read_to_string(&path).unwrap();
    let withdrawn = change(
        &w,
        json!({"kind":"withdraw","id":first["id"],"version":first["version"]}),
    );
    assert_eq!(withdrawn["cleanupPending"], 0);
    assert_eq!(fs::read(&path).unwrap(), b"# hand v1\n");

    let with_new_hand = old_copy.replace("# hand v1\n", "# hand v2\n");
    fs::write(&path, &with_new_hand).unwrap();
    let view = w.memory().unwrap();
    assert_eq!(view["cleanupPending"], 1);
    let targets = view["cleanupTargets"].as_array().unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0]["filename"], "AGENTS.md");
    assert_eq!(targets[0]["folder"], "project");
    assert_eq!(targets[0]["status"], "unverified");
    assert!(!view.to_string().contains(repo.path().to_str().unwrap()));
    assert_eq!(fs::read_to_string(&path).unwrap(), with_new_hand);

    let cleaned = change(&w, json!({"kind":"retryCleanup"}));
    assert_eq!(cleaned["cleanupPending"], 0);
    assert!(cleaned.get("cleanupTargets").is_none());
    assert_eq!(fs::read(&path).unwrap(), b"# hand v2\n");

    let tampered = with_new_hand.replace("旧规则", "手动改写");
    fs::write(&path, &tampered).unwrap();
    assert_eq!(
        w.memory().unwrap()["cleanupTargets"][0]["status"],
        "unverified"
    );
    let failed = change(&w, json!({"kind":"retryCleanup"}));
    assert_eq!(failed["cleanupPending"], 1);
    assert_eq!(failed["cleanupTargets"][0]["status"], "changed");
    assert_eq!(fs::read_to_string(&path).unwrap(), tampered);

    let replacement = add(&w, "project", "新规则")["items"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    let (p, preview) = w
        .preview_rules(&dir, request(&w, &replacement["id"], "AGENTS.md"))
        .unwrap();
    assert_eq!(preview["status"], "import");
    assert_eq!(preview["current"], "手动改写");
    assert!(matches!(confirm(&w, p, Decision::Bind), Err(UnsafeInput)));
    assert_eq!(fs::read_to_string(&path).unwrap(), tampered);

    fs::write(&path, &with_new_hand).unwrap();
    assert_eq!(
        change(&w, json!({"kind":"retryCleanup"}))["cleanupPending"],
        0
    );
    assert_eq!(fs::read(&path).unwrap(), b"# hand v2\n");

    let same_text = add(&w, "project", "旧规则")["items"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    bind(&w, &dir, &same_text["id"], "AGENTS.md");
    let approved = fs::read(&path).unwrap();
    assert_eq!(w.memory().unwrap()["cleanupPending"], 0);
    let same_db = Workspace::open(w.db.clone()).unwrap();
    assert_eq!(same_db.memory().unwrap()["cleanupPending"], 0);
    let restored = workspace("https://primary.invalid");
    assert_eq!(
        change(&restored, json!({"kind":"retryCleanup"}))["cleanupPending"],
        0
    );
    assert_eq!(fs::read(&path).unwrap(), approved);
}

#[test]
#[serial_test::serial]
fn memory513_restored_superseded_copy_triggers_import_conflict_and_blocks_blind_withdraw() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let repo = tempfile::tempdir().unwrap();
    let dir = repo.path().join("project");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("AGENTS.md");
    fs::write(&path, b"\xef\xbb\xbf# hand\r\n").unwrap();

    let v1 = add(&w, "project", "第一版")["items"][0].clone();
    let v2 = add(&w, "project", "第二版")["items"][1].clone();
    let v3 = add(&w, "project", "第三版")["items"][2].clone();
    bind(&w, &dir, &v1["id"], "AGENTS.md");
    let copy_v1 = fs::read(&path).unwrap();

    let (p, view) = w
        .preview_rules(&dir, request(&w, &v2["id"], "AGENTS.md"))
        .unwrap();
    assert_eq!(view["status"], "update");
    assert_eq!(
        confirm(&w, p, Decision::Sync).unwrap()["status"],
        "verified"
    );
    let copy_v2 = fs::read(&path).unwrap();

    fs::write(&path, &copy_v1).unwrap();
    let (p, view) = w
        .preview_rules(&dir, request(&w, &v2["id"], "AGENTS.md"))
        .unwrap();
    assert_eq!(view["status"], "import");
    assert_eq!(view["current"], "第一版");
    assert_eq!(view["proposed"], "第二版");
    assert!(matches!(confirm(&w, p, Decision::Sync), Err(UnsafeInput)));
    assert_eq!(fs::read(&path).unwrap(), copy_v1);

    let (p, view) = w
        .preview_rules(&dir, request(&w, &v3["id"], "AGENTS.md"))
        .unwrap();
    assert_eq!(view["status"], "conflict");
    assert!(matches!(confirm(&w, p, Decision::Sync), Err(UnsafeInput)));
    assert_eq!(fs::read(&path).unwrap(), copy_v1);

    let after = change(
        &w,
        json!({"kind":"withdraw","id":v2["id"],"version":v2["version"]}),
    );
    assert_eq!(after["cleanupPending"], 1);
    let targets = after["cleanupTargets"].as_array().unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0]["filename"], "AGENTS.md");
    assert_eq!(targets[0]["folder"], "project");
    assert_eq!(targets[0]["status"], "changed");
    assert_eq!(fs::read(&path).unwrap(), copy_v1);

    fs::write(&path, &copy_v2).unwrap();
    let cleaned = change(&w, json!({"kind":"retryCleanup"}));
    assert_eq!(cleaned["cleanupPending"], 0);
    assert!(cleaned.get("cleanupTargets").is_none());
    assert_eq!(fs::read(&path).unwrap(), b"\xef\xbb\xbf# hand\r\n");
}

#[cfg(target_os = "macos")]
#[test]
#[serial_test::serial]
fn memory513_readonly_file_in_writable_dir_rejects_sync_without_overwrite() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let repo = tempfile::tempdir().unwrap();
    let dir = repo.path().join("writable");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    let path = dir.join("AGENTS.md");
    fs::write(&path, b"# readonly hand\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
    let original_ino = fs::metadata(&path).unwrap().ino();

    let first = add(&w, "project", "规则甲")["items"][0].clone();
    let second = add(&w, "project", "规则乙")["items"][1].clone();

    let (p, v) = w
        .preview_rules(&dir, request(&w, &first["id"], "AGENTS.md"))
        .unwrap();
    assert_eq!(v["status"], "bind");
    assert!(matches!(confirm(&w, p, Decision::Bind), Err(Stale)));
    let meta = fs::metadata(&path).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"# readonly hand\n");
    assert_eq!(meta.permissions().mode() & 0o777, 0o444);
    assert_eq!(meta.ino(), original_ino);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    assert_eq!(w.memory().unwrap()["cleanupPending"], 0);

    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    bind(&w, &dir, &first["id"], "AGENTS.md");
    let bound = fs::read(&path).unwrap();
    assert!(bound.starts_with(b"# readonly hand\n"));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
    let bound_ino = fs::metadata(&path).unwrap().ino();

    let (p, v) = w
        .preview_rules(&dir, request(&w, &second["id"], "AGENTS.md"))
        .unwrap();
    assert_eq!(v["status"], "update");
    assert!(matches!(confirm(&w, p, Decision::Sync), Err(Stale)));
    let meta = fs::metadata(&path).unwrap();
    assert_eq!(fs::read(&path).unwrap(), bound);
    assert_eq!(meta.permissions().mode() & 0o777, 0o444);
    assert_eq!(meta.ino(), bound_ino);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    assert_eq!(w.memory().unwrap()["cleanupPending"], 0);
}

#[cfg(target_os = "macos")]
#[test]
#[serial_test::serial]
fn memory513_permission_change_invalidates_preview_even_if_still_writable() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let w = workspace("https://primary.invalid");
    let repo = tempfile::tempdir().unwrap();
    let path = repo.path().join("AGENTS.md");
    fs::write(&path, b"manual\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let item = add(&w, "project", "规则")["items"][0].clone();
    let (p, _) = w
        .preview_rules(repo.path(), request(&w, &item["id"], "AGENTS.md"))
        .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(matches!(confirm(&w, p, Decision::Bind), Err(Stale)));
    assert_eq!(fs::read(&path).unwrap(), b"manual\n");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(w.memory().unwrap()["cleanupPending"], 0);
    bind(&w, repo.path(), &item["id"], "AGENTS.md");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}
