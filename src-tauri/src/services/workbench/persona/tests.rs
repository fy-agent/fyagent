use super::*;
use crate::{config::TestHomeGuard, services::workbench::tests::workspace};
use std::fs;

fn fixture(f: impl FnOnce(&Workspace, &Path)) {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    f(&workspace("https://primary.invalid"), root.path());
}
fn resolve_test(app: App, root: Option<&Path>) -> Result<Destination> {
    let dir = match root {
        Some(dir) if app == App::Omp => dir.join(".omp"),
        Some(dir) => dir.to_owned(),
        None => config::get_home_dir().join(match app {
            App::Codex => ".codex",
            App::Opencode => ".config/opencode",
            App::Omp => ".omp/agent",
        }),
    };
    Ok(Destination {
        path: dir.join("AGENTS.md"),
        instance: format!("{app:?}-one"),
        missing: vec![],
    })
}
fn doc(text: &str) -> Document {
    Document {
        id: Uuid::new_v4(),
        title: "回应".into(),
        body: text.into(),
        version: 0,
        targets: vec![App::Codex, App::Opencode, App::Omp],
        source: "manual".into(),
        usage: None,
        condition: None,
        category: None,
    }
}
fn save(w: &Workspace, scope: Scope, documents: Vec<Document>) -> State {
    let revision = w.persona_read(scope).unwrap().revision;
    w.persona_save(Save {
        scope,
        revision,
        documents,
    })
    .unwrap()
}
fn preview(w: &Workspace, state: &State, root: Option<&Path>) -> (Option<Plan>, Report) {
    w.plan_persona(
        Preview {
            scope: state.scope,
            revision: state.revision,
            targets: vec![App::Codex, App::Opencode, App::Omp],
        },
        root.map(Path::to_owned),
        resolve_test,
    )
    .unwrap()
}
fn write(w: &Workspace, state: &State, root: Option<&Path>) -> Report {
    let (plan, view) = preview(w, state, root);
    let plan = plan.unwrap();
    plan.verify(view.token.unwrap()).unwrap();
    w.apply_with(plan, resolve_test).unwrap()
}

#[test]
#[serial_test::serial]
fn persona_source_revision_survives_restart_and_rejects_deleted_ids() {
    fixture(|w, _| {
        let scope = Scope::Personal;
        let empty = w.persona_read(scope).unwrap();
        let saved = save(w, scope, vec![doc("一"), doc("二")]);
        let reopened = Workspace::open(w.db.clone()).unwrap();
        assert_eq!(
            reopened.persona_read(scope).unwrap().documents,
            saved.documents
        );
        assert!(w.persona_read(Scope::Project).unwrap().documents.is_empty());
        assert!(matches!(
            w.persona_save(Save {
                scope,
                revision: empty.revision,
                documents: vec![]
            }),
            Err(Stale)
        ));
        let mut changed = saved.documents.clone();
        changed.reverse();
        changed[0].body = "已修改".into();
        let second = save(w, scope, changed);
        assert_eq!(second.documents[0], saved.documents[0]);
        assert_eq!(second.documents[1].version, 2);
        let removed = save(w, scope, vec![second.documents[0].clone()]);
        let mut stale = second.documents[1].clone();
        stale.version = 0;
        assert!(matches!(
            w.persona_save(Save {
                scope,
                revision: removed.revision,
                documents: vec![stale]
            }),
            Err(Stale)
        ));
        assert_eq!(w.persona_read(scope).unwrap().documents, removed.documents);
    });
}

#[test]
#[serial_test::serial]
fn persona_shared_file_is_written_once_preserving_rules_handwriting_crlf_and_undo() {
    fixture(|w, home| {
        let dir = home.join("project");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("AGENTS.md");
        let original="笔记\r\n<!-- fyagent:managed:start -->\r\n单独的项目规则\r\n<!-- fyagent:managed:end -->\r\n";
        fs::write(&path, original).unwrap();
        let scope = Scope::Project;
        let mut second = doc("先询问");
        second.targets = vec![App::Opencode];
        let state = save(w, scope, vec![doc("中文"), second]);
        let report = write(w, &state, Some(&dir));
        assert_eq!(report.files.len(), 2);
        assert!(
            report.files.iter().all(|f| f.status == Status::Written),
            "{report:?}"
        );
        let shared = report.files.iter().find(|f| f.targets.len() == 2).unwrap();
        assert_eq!(shared.document_ids.len(), 2);
        assert_eq!(shared.after, "中文\r\n\r\n先询问");
        assert!(fs::read_to_string(&path).unwrap().starts_with(original));
        let (nothing, latest) = preview(w, &state, Some(&dir));
        assert!(nothing.is_none() && latest.files.iter().all(|f| f.status == Status::Unchanged));
        let next = save(w, scope, vec![state.documents[0].clone()]);
        let change = write(w, &next, Some(&dir));
        assert_eq!(
            change
                .files
                .iter()
                .filter(|f| f.status == Status::Written)
                .count(),
            1
        );
        let body = fs::read_to_string(&path).unwrap();
        assert!(!body.contains("先询问"));
        fs::write(&path, format!("我新写的\r\n{body}")).unwrap();
        let reopened = Workspace::open(w.db.clone()).unwrap();
        let receipt = reopened.persona_read(scope).unwrap().last_receipt;
        assert_eq!(receipt, change.receipt);
        let undone = reopened
            .undo_with(
                Undo {
                    scope,
                    receipt: receipt.unwrap(),
                },
                resolve_test,
            )
            .unwrap();
        assert!(w.persona_read(scope).unwrap().last_receipt.is_none());
        assert_eq!(undone.files[0].status, Status::Undone);
        let restored = fs::read_to_string(&path).unwrap();
        assert!(restored.starts_with("我新写的\r\n") && restored.contains("先询问"));
        assert_eq!(w.persona_read(scope).unwrap().documents.len(), 1);
        let empty = save(w, scope, vec![]);
        let withdrawn = write(w, &empty, Some(&dir));
        assert!(withdrawn.files.iter().all(|f| f.status == Status::Written));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            format!("我新写的\r\n{original}")
        );
        assert!(!dir.join(".omp/AGENTS.md").exists());
    });
}

#[test]
#[serial_test::serial]
fn persona_external_change_after_preview_or_before_undo_is_never_overwritten() {
    fixture(|w, home| {
        let scope = Scope::Personal;
        let saved = save(w, scope, vec![doc("原文")]);
        let first = write(w, &saved, None);
        let path = home.join(".codex/AGENTS.md");
        let mut changed = saved.documents;
        changed[0].body = "新文".into();
        let updated = save(w, scope, changed);
        let plan = preview(w, &updated, None).0.unwrap();
        let manual = fs::read_to_string(&path)
            .unwrap()
            .replace("原文", "外部修改");
        fs::write(&path, &manual).unwrap();
        let second = w.apply_with(plan, resolve_test).unwrap();
        let conflict = second
            .files
            .iter()
            .find(|f| f.targets == [App::Codex])
            .unwrap();
        assert_eq!(conflict.status, Status::Conflict);
        assert_eq!(conflict.before, "外部修改");
        assert_eq!(conflict.after, "新文");
        let undo = w
            .undo_with(
                Undo {
                    scope,
                    receipt: first.receipt.unwrap(),
                },
                resolve_test,
            )
            .unwrap();
        assert_eq!(undo.files[0].status, Status::Conflict);
        assert_eq!(fs::read_to_string(path).unwrap(), manual);
    });
}
#[test]
#[serial_test::serial]
fn persona_missing_dependencies_and_stale_confirmation_cannot_write() {
    fixture(|w, home| {
        let scope = Scope::Personal;
        let state = save(w, scope, vec![doc("明确确认")]);
        let req = Preview {
            scope,
            revision: state.revision,
            targets: vec![App::Omp],
        };
        let (plan, report) = w
            .plan_persona(req, None, |app, root| {
                let mut dest = resolve_test(app, root)?;
                dest.missing.push("Oh My Pi".into());
                Ok(dest)
            })
            .unwrap();
        assert!(plan.is_none());
        assert_eq!(report.files[0].status, Status::Incomplete);
        assert!(!report.files[0]
            .install_prompt
            .as_ref()
            .unwrap()
            .contains("明确确认"));
        let plan = preview(w, &state, None).0.unwrap();
        save(w, scope, vec![]);
        assert!(matches!(w.apply_with(plan, resolve_test), Err(Stale)));
        assert!(!home.join(".omp").exists());
    });
}

#[test]
#[serial_test::serial]
fn persona_invalid_destination_does_not_mask_an_independent_reader() {
    fixture(|w, _| {
        let state = save(w, Scope::Personal, vec![doc("文本")]);
        let preview = Preview {
            scope: state.scope,
            revision: state.revision,
            targets: vec![App::Codex, App::Omp],
        };
        let (plan, report) = w
            .plan_persona(preview, None, |app, root| {
                if app == App::Omp {
                    Err(Storage)
                } else {
                    resolve_test(app, root)
                }
            })
            .unwrap();
        assert!(plan.is_some());
        assert!(report
            .files
            .iter()
            .any(|f| f.targets == [App::Omp] && f.status == Status::Failed));
        assert!(report
            .files
            .iter()
            .any(|f| f.targets == [App::Codex] && f.status == Status::Ready));
    });
}

#[test]
#[serial_test::serial]
fn persona_unassigned_document_can_be_saved_but_preview_still_needs_a_target() {
    fixture(|w, _| {
        let mut draft = doc("待分配");
        draft.targets.clear();
        let state = save(w, Scope::Personal, vec![draft]);
        assert!(state.documents[0].targets.is_empty());
        assert!(matches!(
            w.plan_persona(
                Preview {
                    scope: Scope::Personal,
                    revision: state.revision,
                    targets: vec![],
                },
                None,
                resolve_test
            ),
            Err(UnsafeInput)
        ));
        assert!(preview(w, &state, None).0.is_none());
    });
}

fn omp_priority(app: App, root: Option<&Path>) -> Result<Destination> {
    if app != App::Omp {
        return resolve_test(app, root);
    }
    let mut dest = resolve(app, root)?;
    dest.missing.clear();
    Ok(dest)
}

#[test]
#[serial_test::serial]
fn persona_undo_deleted_omp_file_keeps_the_shared_fallback_intact() {
    fixture(|w, home| {
        let project = home.join("project");
        fs::create_dir_all(&project).unwrap();
        let scope = Scope::Project;
        let publish = |state: State| {
            let (plan, _) = w
                .plan_persona(
                    Preview {
                        scope,
                        revision: state.revision,
                        targets: vec![App::Codex, App::Omp],
                    },
                    Some(project.clone()),
                    omp_priority,
                )
                .unwrap();
            w.apply_with(plan.unwrap(), omp_priority).unwrap()
        };
        let state = save(w, scope, vec![doc("保留这一段")]);
        let mut docs = state.documents.clone();
        publish(state);
        let own = project.join(".omp/AGENTS.md");
        let shared = project.join("AGENTS.md");
        let original = fs::read(&own).unwrap();
        let other = fs::read(&shared).unwrap();
        docs[0].targets = vec![App::Codex];
        let report = publish(save(w, scope, docs));
        let receipt = report.receipt.unwrap();
        assert!(!own.exists());
        assert_eq!(omp_priority(App::Omp, Some(&project)).unwrap().path, shared);
        fs::write(&own, "外部新建").unwrap();
        let conflict = w.undo_with(Undo { scope, receipt }, omp_priority).unwrap();
        assert_eq!(conflict.files[0].status, Status::Conflict);
        assert_eq!(fs::read_to_string(&own).unwrap(), "外部新建");
        fs::remove_file(&own).unwrap();
        let result = w.undo_with(Undo { scope, receipt }, omp_priority).unwrap();
        assert_eq!(result.files[0].status, Status::Undone);
        assert_eq!(fs::read(&own).unwrap(), original);
        assert_eq!(fs::read(&shared).unwrap(), other);
    });
}

fn switched_profile(app: App, root: Option<&Path>) -> Result<Destination> {
    let mut dest = resolve_test(app, root)?;
    if app == App::Codex {
        dest.instance = "codex-two".into();
    }
    Ok(dest)
}

fn codex_plan(w: &Workspace, state: &State, resolver: Resolver) -> (Option<Plan>, Report) {
    w.plan_persona(
        Preview {
            scope: state.scope,
            revision: state.revision,
            targets: vec![App::Codex],
        },
        None,
        resolver,
    )
    .unwrap()
}

#[test]
#[serial_test::serial]
fn persona_profile_change_requires_fresh_preview_but_not_permanent_conflict() {
    fixture(|w, home| {
        let scope = Scope::Personal;
        let state = save(w, scope, vec![doc("第一版")]);
        let mut docs = state.documents;
        write(w, &w.persona_read(scope).unwrap(), None);
        docs[0].body = "第二版".into();
        let updated = save(w, scope, docs);
        let stale = codex_plan(w, &updated, resolve_test).0.unwrap();
        assert_eq!(
            w.apply_with(stale, switched_profile).unwrap().files[0].status,
            Status::Conflict
        );
        let (plan, view) = codex_plan(w, &updated, switched_profile);
        assert_eq!(view.files[0].status, Status::Ready);
        let report = w.apply_with(plan.unwrap(), switched_profile).unwrap();
        let receipt = report.receipt.unwrap();
        assert!(w.undo_with(Undo { scope, receipt }, resolve_test).is_err());
        assert_eq!(
            w.undo_with(Undo { scope, receipt }, switched_profile)
                .unwrap()
                .files[0]
                .status,
            Status::Undone
        );
        assert!(fs::read_to_string(home.join(".codex/AGENTS.md"))
            .unwrap()
            .contains("第一版"));
    });
}

#[test]
#[serial_test::serial]
fn persona_rebinds_only_after_conflict_is_cleared_and_reviewed_again() {
    fixture(|w, home| {
        let scope = Scope::Personal;
        let state = save(w, scope, vec![doc("原文")]);
        write(w, &state, None);
        let folder = home.join(".codex");
        let path = folder.join("AGENTS.md");
        let edited = fs::read_to_string(&path)
            .unwrap()
            .replace("原文", "手动改动");
        fs::write(&path, &edited).unwrap();
        let (plan, report) = codex_plan(w, &state, resolve_test);
        assert!(plan.is_none());
        assert_eq!(report.files[0].status, Status::Conflict);
        fs::rename(&folder, home.join("previous")).unwrap();
        fs::create_dir(&folder).unwrap();
        fs::write(&path, "我的说明\n").unwrap();
        let (plan, view) = codex_plan(w, &state, resolve_test);
        assert_eq!(view.files[0].status, Status::Ready);
        let published = w.apply_with(plan.unwrap(), resolve_test).unwrap();
        let receipt = published.receipt.unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("原文"));
        w.undo_with(Undo { scope, receipt }, resolve_test).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "我的说明\n");
        assert_eq!(
            fs::read_to_string(home.join("previous/AGENTS.md")).unwrap(),
            edited
        );
    });
}

#[test]
#[serial_test::serial]
fn persona_matching_external_edit_can_be_confirmed_without_rewriting_the_file() {
    fixture(|w, home| {
        let scope = Scope::Personal;
        let state = save(w, scope, vec![doc("原文")]);
        write(w, &state, None);
        let path = home.join(".codex/AGENTS.md");
        let external = fs::read_to_string(&path)
            .unwrap()
            .replace("原文", "用户校正");
        fs::write(&path, &external).unwrap();
        let stamp = fs::metadata(&path).unwrap().modified().unwrap();
        let mut docs = state.documents;
        docs[0].body = "用户校正".into();
        let aligned = save(w, scope, docs);
        let plan = codex_plan(w, &aligned, resolve_test).0.unwrap();
        let result = w.apply_with(plan, resolve_test).unwrap();
        assert_eq!(result.files[0].status, Status::Unchanged);
        assert!(result.receipt.is_none());
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), stamp);
        assert_eq!(fs::read_to_string(&path).unwrap(), external);
        let mut docs = aligned.documents;
        docs[0].body = "继续修改".into();
        let updated = save(w, scope, docs);
        let plan = codex_plan(w, &updated, resolve_test).0.unwrap();
        let report = w.apply_with(plan, resolve_test).unwrap();
        assert_eq!(report.files[0].status, Status::Written);
    });
}

#[test]
#[serial_test::serial]
fn persona_usage_modes_and_legacy_documents_are_distinct() {
    fixture(|w, _| {
        let mut conditional = doc("先核对原文");
        conditional.usage = Some(Usage::Conditional);
        conditional.condition = Some("处理引用时".into());
        let mut manual = doc("由我选择后再提供");
        manual.usage = Some(Usage::Manual);
        assert!(manual.validate().is_err());
        manual.targets.clear();
        let legacy = doc("短句");
        let old = serde_json::to_value(&legacy).unwrap();
        assert!(old.get("usage").is_none());
        let state = save(w, Scope::Personal, vec![legacy, conditional, manual]);
        assert!(state.last_published.is_empty());
        let report = write(w, &state, None);
        let published = w.persona_read(Scope::Personal).unwrap();
        assert_eq!(published.last_published.len(), 2);
        assert_eq!(published.last_published[0].targets.len(), 3);
        for file in report.files {
            assert!(file.after.starts_with("短句\n\n仅在"));
            assert!(file.after.contains("处理引用时"));
            assert!(file.after.ends_with("先核对原文"));
            assert_eq!(file.document_ids.len(), 2);
            assert_eq!(file.status, Status::Written);
            assert!(file.elapsed_ms.is_some());
        }
    });
}

#[test]
#[serial_test::serial]
fn persona_stop_at_a_verified_file_restores_only_this_batch_in_reverse_order() {
    fixture(|w, home| {
        let scope = Scope::Personal;
        let state = save(w, scope, vec![doc("原文")]);
        let first = write(w, &state, None);
        let mut docs = state.documents;
        docs[0].body = "修改".into();
        let state = save(w, scope, docs);
        let plan = preview(w, &state, None).0.unwrap();
        let token = plan.token;
        let gate = Control::default();
        gate.arm(Some(token));
        assert!(!gate.cancel(Uuid::new_v4()));
        let restored = std::cell::RefCell::new(Vec::new());
        let observe = |event: progress::Progress| {
            if event.stage == Stage::Verified && event.file_index == 1 {
                assert!(gate.cancel(token));
            }
            if event.stage == Stage::Restored {
                restored.borrow_mut().push(event.file_index);
            }
        };
        let report = w
            .apply_observed(plan, resolve_test, &Run::new(token, &gate, &observe))
            .unwrap();
        assert_eq!(*restored.borrow(), vec![1, 0]);
        assert!(w.persona_read(scope).unwrap().last_published.is_empty());
        assert_eq!(report.files[2].status, Status::Stopped);
        assert!(report.receipt.is_none());
        assert_eq!(w.persona_read(scope).unwrap().last_receipt, first.receipt);
        for f in report.files {
            let path = resolve_test(f.targets[0], None).unwrap().path;
            assert!(path.starts_with(home));
            assert!(fs::read_to_string(path).unwrap().contains("原文"));
        }
        assert!(!gate.cancel(token));
    });
}

#[test]
#[serial_test::serial]
fn persona_stop_protects_external_changes_and_final_check_seals_stop() {
    fixture(|w, _| {
        for cancel in [true, false] {
            let state = save(
                w,
                Scope::Personal,
                vec![doc(if cancel { "首次" } else { "再次" })],
            );
            let plan = preview(w, &state, None).0.unwrap();
            let token = plan.token;
            let gate = Control::default();
            gate.arm(Some(token));
            let path = plan.files[0].path.clone();
            let observe = |event: progress::Progress| {
                if event.stage == Stage::Verified && event.file_index == 0 {
                    fs::write(&path, "另一个程序的内容").unwrap();
                    if cancel {
                        assert!(gate.cancel(token));
                    }
                }
                if event.stage == Stage::Finalizing {
                    assert!(!gate.cancel(token));
                }
            };
            let report = w
                .apply_observed(plan, resolve_test, &Run::new(token, &gate, &observe))
                .unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), "另一个程序的内容");
            assert_eq!(report.files[0].status, Status::Unverified);
        }
    });
}
