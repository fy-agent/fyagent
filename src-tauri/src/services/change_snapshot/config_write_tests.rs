use super::super::{list, receipts::lookup_operation, tests::fixture, undo};
use super::*;
use crate::services::snapshot_domains::ManagedSnapshotDomain;
use std::{fs, sync::Arc};

struct Home {
    _temp: tempfile::TempDir,
    _guard: config::TestHomeGuard,
    settings: crate::settings::AppSettings,
}

impl Drop for Home {
    fn drop(&mut self) {
        crate::settings::replace_settings_in_memory_for_test(self.settings.clone())
    }
}

fn setup() -> (Home, AppState) {
    let (temp, root, _) = fixture();
    let guard = config::TestHomeGuard::set(&root);
    let settings = crate::settings::get_settings();
    crate::settings::replace_settings_in_memory_for_test(Default::default());
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    state.db.ensure_route_incarnation().unwrap();
    (
        Home {
            _temp: temp,
            _guard: guard,
            settings,
        },
        state,
    )
}

fn prompt(id: &str, enabled: bool) -> Prompt {
    Prompt {
        id: id.into(),
        name: "synthetic".into(),
        content: format!("PRIVATE-SENTINEL-{id}"),
        description: None,
        created_at: Some(1),
        updated_at: Some(2),
        enabled,
    }
}

fn upsert(prompt: Prompt) -> UserConfigWrite {
    UserConfigWrite::PromptUpsert {
        app: AppType::Claude,
        id: prompt.id.clone(),
        prompt,
    }
}

fn apply(state: &AppState, request: UserConfigWrite) -> OperationReceipt {
    let write = preview_user_config_write(state, request.clone()).unwrap();
    let reply = request.execute(state, &write).unwrap();
    assert_eq!(
        reply,
        lookup_operation(&write.operation_id).unwrap().unwrap()
    );
    assert_eq!(reply, request.execute(state, &write).unwrap());
    assert!(!json!(reply).to_string().contains("PRIVATE-SENTINEL"));
    reply
}

fn changed(state: &AppState, request: UserConfigWrite) -> String {
    let result = apply(state, request);
    assert_eq!(result.state, ItemState::Confirmed);
    assert_eq!(result.confirmed_net_changed_count, 1);
    result.snapshot_id.unwrap()
}

fn restore(state: &AppState, id: &str) {
    assert_eq!(
        undo(id, false, None, &ManagedSnapshotDomain(state))
            .unwrap()
            .status,
        "undone"
    );
}

#[test]
#[serial_test::serial]
fn crud508_prompt_switch_edit_disable_delete_restore_only_owned_entries() {
    let (_home, state) = setup();
    let path = prompt_file_path(&AppType::Claude).unwrap();
    let old = prompt("old", true);
    let next = prompt("new", false);
    let first = changed(&state, upsert(old.clone()));
    changed(&state, upsert(next.clone()));
    let switch = changed(
        &state,
        UserConfigWrite::PromptEnable {
            app: AppType::Claude,
            id: next.id.clone(),
        },
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), next.content);
    let mut p = next.clone();
    p.enabled = true;
    p.updated_at = Some(10);
    assert_eq!(apply(&state, upsert(p.clone())).state, ItemState::Unchanged);
    p.content = "PRIVATE-SENTINEL-edited".into();
    let edit = changed(&state, upsert(p.clone()));
    assert_eq!(fs::read_to_string(&path).unwrap(), p.content);
    p.enabled = false;
    let disable = changed(&state, upsert(p.clone()));
    assert_eq!(fs::read(&path).unwrap(), b"");
    let delete = changed(
        &state,
        UserConfigWrite::PromptDelete {
            app: AppType::Claude,
            id: p.id.clone(),
        },
    );
    state
        .db
        .save_prompt("claude", &prompt("independent", false))
        .unwrap();
    restore(&state, &delete);
    assert!(!state.db.get_prompts("claude").unwrap()[&p.id].enabled);
    restore(&state, &disable);
    assert_eq!(fs::read_to_string(&path).unwrap(), p.content);
    restore(&state, &edit);
    assert_eq!(fs::read_to_string(&path).unwrap(), next.content);
    restore(&state, &switch);
    assert_eq!(fs::read_to_string(&path).unwrap(), old.content);
    let rows = state.db.get_prompts("claude").unwrap();
    assert!(rows[&old.id].enabled);
    assert!(!rows[&next.id].enabled);
    assert!(rows.contains_key("independent"));
    restore(&state, &first);
    assert!(!path.exists());
    assert!(!json!(list(None).unwrap())
        .to_string()
        .contains("PRIVATE-SENTINEL"));
}

#[test]
#[serial_test::serial]
fn crud508_snapshot_rejects_forced_file_and_database_drift() {
    let (_home, state) = setup();
    let domain = ManagedSnapshotDomain(&state);
    let path = prompt_file_path(&AppType::Claude).unwrap();
    let mut p = prompt("owned", true);
    let id = changed(&state, upsert(p.clone()));
    fs::write(&path, "outside").unwrap();
    let conflict = undo(&id, false, None, &domain).unwrap();
    assert_eq!(conflict.status, "conflict");
    assert_eq!(
        undo(&id, true, Some(&conflict.conflict_paths), &domain)
            .unwrap()
            .status,
        "conflict"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "outside");
    fs::write(&path, &p.content).unwrap();
    p.name = "external title".into();
    state.db.save_prompt("claude", &p).unwrap();
    assert_eq!(undo(&id, true, None, &domain).unwrap().status, "conflict");
    assert_eq!(fs::read_to_string(&path).unwrap(), p.content);
    assert_eq!(state.db.get_prompts("claude").unwrap()[&p.id].name, p.name);
}

#[test]
#[serial_test::serial]
fn crud508_preview_binds_payload_file_rows_operation_and_database_incarnation() {
    let (_home, state) = setup();
    let p = prompt("bound", true);
    let request = upsert(p.clone());
    let path = prompt_file_path(&AppType::Claude).unwrap();
    let before = json!(list(None).unwrap());
    let mut changed_id = preview_user_config_write(&state, request.clone()).unwrap();
    changed_id.operation_id = Uuid::new_v4().to_string();
    assert_eq!(
        request.execute(&state, &changed_id).unwrap().state,
        ItemState::Conflict
    );
    let rebound = preview_user_config_write(&state, request.clone()).unwrap();
    let different = upsert(prompt("other", true));
    assert_eq!(
        different.execute(&state, &rebound).unwrap().state,
        ItemState::Conflict
    );
    assert_eq!(
        request.execute(&state, &rebound).unwrap_err().reason,
        "operation_conflict"
    );
    let old = preview_user_config_write(&state, request.clone()).unwrap();
    let replacement = AppState::new(Arc::new(Database::memory().unwrap()));
    replacement.db.ensure_route_incarnation().unwrap();
    assert_ne!(
        replacement.db.route_incarnation().unwrap(),
        state.db.route_incarnation().unwrap()
    );
    assert_eq!(
        request.execute(&replacement, &old).unwrap().state,
        ItemState::Conflict
    );
    let old = preview_user_config_write(&state, request.clone()).unwrap();
    state
        .db
        .save_prompt("claude", &prompt("bound", false))
        .unwrap();
    assert_eq!(
        request.execute(&state, &old).unwrap().state,
        ItemState::Conflict
    );
    assert!(!path.exists());
    let old = preview_user_config_write(&state, request.clone()).unwrap();
    config::write_text_file(&path, "external").unwrap();
    assert_eq!(
        request.execute(&state, &old).unwrap().state,
        ItemState::Conflict
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "external");
    assert_eq!(json!(list(None).unwrap()), before);
    assert!(!state.db.get_prompts("claude").unwrap()[&p.id].enabled);
}

#[test]
#[serial_test::serial]
fn crud508_mcp_delete_undo_preserves_import_sources_and_live_config() {
    let _installed = crate::agent_install::mock_configuration_targets(|_| {
        crate::agent_install::InstallationInventoryState::Single
    });
    let (_home, state) = setup();
    let mut server = McpServer {
        id: "managed".into(),
        name: "PRIVATE-SENTINEL".into(),
        server: json!({"command":"synthetic","env":{"API_KEY":"PRIVATE-SENTINEL"}}),
        apps: Default::default(),
        description: None,
        homepage: None,
        docs: None,
        tags: vec![],
    };
    server.apps.claude = true;
    let path = mcp::live_config_path(McpTargetId::Claude).unwrap();
    // A fresh, uninstalled Claude intentionally receives no projected file.
    config::write_text_file(&path, r#"{"mcpServers":{},"keep":true}"#).unwrap();
    let insert = changed(
        &state,
        UserConfigWrite::McpUpsert {
            expected: None,
            create_only: true,
            server: server.clone(),
        },
    );
    let raw = fs::read(&path).unwrap();
    let original = server.clone();
    server.server["command"] = json!("edited");
    assert!(preview_user_config_write(
        &state,
        UserConfigWrite::McpUpsert {
            expected: None,
            create_only: true,
            server: server.clone()
        }
    )
    .is_err());
    assert_eq!(fs::read(&path).unwrap(), raw);
    let edit = changed(
        &state,
        UserConfigWrite::McpUpsert {
            expected: Some(Box::new(McpEditorBaseline {
                original: original.clone(),
                retain_only: vec![],
            })),
            create_only: false,
            server: server.clone(),
        },
    );
    assert_ne!(fs::read(&path).unwrap(), raw);
    restore(&state, &edit);
    assert_eq!(fs::read(&path).unwrap(), raw);
    state
        .db
        .set_setting("mcp_import_sources_v1:managed", r#"["claude","codex"]"#)
        .unwrap();
    let old = state.db.mcp_image("managed").unwrap();
    let deletion = changed(
        &state,
        UserConfigWrite::McpDelete {
            id: server.id.clone(),
        },
    );
    assert_eq!(
        json!(state.db.mcp_image("managed").unwrap()),
        json!([null, null])
    );
    restore(&state, &deletion);
    assert_eq!(json!(state.db.mcp_image("managed").unwrap()), json!(old));
    assert_eq!(fs::read(&path).unwrap(), raw);
    assert_eq!(
        undo(&insert, false, None, &ManagedSnapshotDomain(&state))
            .unwrap()
            .status,
        "conflict"
    );
}

#[test]
#[serial_test::serial]
fn crud508_rotating_preimage_never_offers_an_undo() {
    let (_home, state) = setup();
    let mut p = prompt("private", false);
    p.content = "refresh_token=PRIVATE-SENTINEL".into();
    state.db.save_prompt("claude", &p).unwrap();
    let result = apply(
        &state,
        UserConfigWrite::PromptDelete {
            app: AppType::Claude,
            id: p.id,
        },
    );
    assert_eq!(result.state, ItemState::Confirmed);
    assert!(result.snapshot_id.is_none());
    let latest = &list(Some(1)).unwrap()[0];
    assert!(!latest.can_undo);
    assert!(undo(
        &latest.snapshot_id,
        false,
        None,
        &ManagedSnapshotDomain(&state)
    )
    .is_err());
}

#[test]
#[serial_test::serial]
fn crud508_escaped_authorization_and_postimage_do_not_issue_restore_authority() {
    let (_home, state) = setup();
    let mut p = prompt("nested", false);
    p.content = r#"{"Authorization":"Bearer PRIVATE-SENTINEL"}"#.into();
    let saved = apply(&state, upsert(p.clone()));
    assert_eq!(saved.state, ItemState::Confirmed);
    assert!(saved.snapshot_id.is_none());
    let removed = apply(
        &state,
        UserConfigWrite::PromptDelete {
            app: AppType::Claude,
            id: p.id,
        },
    );
    assert_eq!(removed.state, ItemState::Confirmed);
    assert!(removed.snapshot_id.is_none());
    for entry in list(Some(2)).unwrap() {
        assert!(!entry.can_undo);
        assert!(!entry.summary.contains("PRIVATE-SENTINEL"));
    }
}

#[test]
#[serial_test::serial]
fn crud508_new_enabled_draft_refused_by_database_is_fully_compensated() {
    let (_home, state) = setup();
    let p = prompt("refused", true);
    let live = prompt_file_path(&AppType::Claude).unwrap();
    let old = prompt("original", true);
    changed(&state, upsert(old.clone()));
    let baseline = json!(list(None).unwrap());
    state.db.reject_prompt_state_for_test(&p.id, true, true);
    assert!(upsert(p.clone()).apply(&state, None).is_err());
    let current = state.db.get_prompts("claude").unwrap();
    assert!(current[&old.id].enabled);
    assert!(!current.contains_key(&p.id));
    assert_eq!(fs::read_to_string(live).unwrap(), old.content);
    assert_eq!(json!(list(None).unwrap()), baseline);
}

#[test]
#[serial_test::serial]
fn crud508_legacy_delete_preserves_successful_targets_as_one_reversible_partial_change() {
    let (_home, state) = setup();
    let mut server = McpServer {
        id: "retry".into(),
        name: "synthetic".into(),
        server: json!({"command":"synthetic"}),
        apps: Default::default(),
        description: None,
        homepage: None,
        docs: None,
        tags: vec![],
    };
    server.apps.claude = true;
    server.apps.codex = true;
    let claude = mcp::live_config_path(McpTargetId::Claude).unwrap();
    let codex = mcp::live_config_path(McpTargetId::Codex).unwrap();
    let first = r#"{"mcpServers":{"retry":{"command":"synthetic"}},"keep":true}"#;
    let broken = "[mcp_servers.retry\ncommand = \"synthetic\"";
    config::write_text_file(&claude, first).unwrap();
    config::write_text_file(&codex, broken).unwrap();
    state.db.save_mcp_server(&server).unwrap();
    let error = McpService::delete_server(&state, &server.id).unwrap_err();
    let remaining = state.db.get_mcp_server(&server.id).unwrap().unwrap();
    assert!(remaining.apps.codex);
    assert!(
        !remaining.apps.claude,
        "successful cleanup must remain committed"
    );
    assert!(error.to_string().contains("部分"));
    assert_eq!(fs::read_to_string(&codex).unwrap(), broken);
    let next: Value = serde_json::from_slice(&fs::read(&claude).unwrap()).unwrap();
    assert!(next.pointer("/mcpServers/retry").is_none());
    let summary = &list(Some(1)).unwrap()[0];
    assert!(summary.summary.contains("部分"));
    restore(&state, &summary.snapshot_id);
    assert_eq!(fs::read_to_string(&claude).unwrap(), first);
    assert_eq!(fs::read_to_string(&codex).unwrap(), broken);
    assert_eq!(
        json!(state.db.get_mcp_server(&server.id).unwrap()),
        json!(server)
    );
}

#[test]
#[serial_test::serial]
fn prefs499_mcp_create_rejects_normalized_duplicate_id_or_name() {
    let (_home, state) = setup();
    let original = preference_server();
    let pending = UserConfigWrite::McpUpsert {
        expected: None,
        create_only: true,
        server: McpServer {
            id: "second".into(),
            name: "project ä".into(),
            ..original.clone()
        },
    }
    .plan(&state)
    .unwrap();
    state.db.save_mcp_server(&original).unwrap();
    assert!(matches!(
        pending.record.before.swap(&state.db, &pending.after, true),
        Err(AppError::Conflict(_))
    ));
    for (id, name) in [("second", "project ä"), (" MANAGED ", "Different")] {
        let request = UserConfigWrite::McpUpsert {
            expected: None,
            create_only: true,
            server: McpServer {
                id: id.into(),
                name: name.into(),
                server: json!({"command":"second"}),
                ..original.clone()
            },
        };
        assert!(matches!(
            preview_user_config_write(&state, request),
            Err(AppError::Conflict(_))
        ));
    }
    assert_eq!(state.db.get_all_mcp_servers().unwrap().len(), 1);
    assert_eq!(
        json!(state.db.get_mcp_server("managed").unwrap().unwrap()),
        json!(original)
    );
}

fn preference_server() -> McpServer {
    McpServer {
        id: "managed".into(),
        name: "  Project Ä  ".into(),
        server: json!({"command":"first"}),
        apps: Default::default(),
        description: None,
        homepage: None,
        docs: None,
        tags: vec![],
    }
}

#[test]
#[serial_test::serial]
fn prefs499_compensating_undo_is_scoped_to_the_deleted_server() {
    let (_home, state) = setup();
    state.db.save_mcp_server(&preference_server()).unwrap();
    for (skill, id) in [(false, "managed"), (true, "managed"), (false, "other")] {
        let key = Database::assignment_preference_key(skill, id, "codex");
        state
            .db
            .set_setting(&key, &format!("1:{}", Uuid::new_v4()))
            .unwrap();
    }
    let before = state.db.assignment_preferences().unwrap();
    let plan = UserConfigWrite::McpDelete {
        id: "managed".into(),
    }
    .plan(&state)
    .unwrap();
    plan.record
        .before
        .swap(&state.db, &plan.after, false)
        .unwrap();
    let after = state.db.assignment_preferences().unwrap();
    assert_eq!(after.len(), 2);
    assert!(!after.contains_key(&Database::assignment_preference_key(
        false, "managed", "codex"
    )));
    let domain = ConfigWriteDomain(&state);
    let document = json!(plan.record);
    let current = domain.preflight(&document, &[]).unwrap();
    domain.restore(&document, &current).unwrap();
    assert_eq!(state.db.assignment_preferences().unwrap(), before);
    domain.compensate(&document, &current).unwrap();
    assert!(state.db.get_mcp_server("managed").unwrap().is_none());
    assert_eq!(state.db.assignment_preferences().unwrap(), after);
}

#[test]
#[serial_test::serial]
fn prefs499_mcp_old_image_keeps_its_two_field_encoding() {
    let old = json!({"Mcp":{"id":"managed","row":[null,["codex"]]}});
    let image: Image = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(json!(image), old);
}

#[test]
#[serial_test::serial]
fn prefs499_editor_cannot_enable_absent_targets_or_recreate_a_removed_client() {
    let _installed = crate::agent_install::mock_configuration_targets(|_| {
        crate::agent_install::InstallationInventoryState::Single
    });
    let (_home, state) = setup();
    let mut server = preference_server();
    server.apps.workbuddy = true;
    let path = mcp::live_config_path(McpTargetId::WorkBuddy).unwrap();
    let directory = path.parent().unwrap();
    assert!(!mcp::target_ready_for_assignment(McpTargetId::WorkBuddy).unwrap());
    let request = |create_only| UserConfigWrite::McpUpsert {
        expected: None,
        server: server.clone(),
        create_only,
    };
    for create_only in [true, false] {
        assert!(matches!(
            request(create_only).plan(&state),
            Err(AppError::Conflict(_))
        ));
        assert!(request(create_only).apply(&state, None).is_err());
        assert!(!path.exists());
        assert!(state.db.get_mcp_server("managed").unwrap().is_none());
    }
    fs::create_dir_all(directory).unwrap();
    let preview = preview_user_config_write(&state, request(true)).unwrap();
    fs::remove_dir(directory).unwrap();
    assert!(request(true).apply(&state, Some(&preview)).is_err());
    assert!(state.db.get_mcp_server("managed").unwrap().is_none());
    assert!(!directory.exists());
    state.db.save_mcp_server(&preference_server()).unwrap();
    assert!(request(false).apply(&state, None).is_err());
    assert!(
        !state
            .db
            .get_mcp_server("managed")
            .unwrap()
            .unwrap()
            .apps
            .workbuddy
    );
    state.db.save_mcp_server(&server).unwrap();
    let mut update = server.clone();
    update.description = Some("library edit".into());
    let plan = UserConfigWrite::McpUpsert {
        expected: None,
        server: update.clone(),
        create_only: false,
    };
    assert!(plan.plan(&state).unwrap().record.targets.is_empty());
    plan.apply(&state, None).unwrap();
    let row = state.db.get_mcp_server("managed").unwrap().unwrap();
    assert!(row.apps.workbuddy);
    assert_eq!(row.description, update.description);
    assert!(!directory.exists());
}

#[test]
#[serial_test::serial]
fn prefs499_existing_editor_does_not_overwrite_a_foreign_target_on_enable_or_disable() {
    let _installed = crate::agent_install::mock_configuration_targets(|_| {
        crate::agent_install::InstallationInventoryState::Single
    });
    let (_home, state) = setup();
    let path = mcp::live_config_path(McpTargetId::WorkBuddy).unwrap();
    let foreign = r#"{"mcpServers":{"managed":{"command":"external"}}}"#;
    let codex = mcp::live_config_path(McpTargetId::Codex).unwrap();
    let prior = "[mcp_servers.managed]\ncommand = 'first'\n";
    config::write_text_file(&path, foreign).unwrap();
    config::write_text_file(&codex, prior).unwrap();
    for was_enabled in [false, true] {
        let mut old = preference_server();
        old.apps.codex = true;
        old.apps.workbuddy = was_enabled;
        state.db.save_mcp_server(&old).unwrap();
        let mut server = old.clone();
        server.apps.codex = false;
        server.apps.workbuddy = !was_enabled;
        let request = UserConfigWrite::McpUpsert {
            expected: Some(Box::new(McpEditorBaseline {
                original: old.clone(),
                retain_only: vec![],
            })),
            server,
            create_only: false,
        };
        assert!(matches!(
            request.apply(&state, None),
            Err(AppError::Conflict(_))
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), foreign);
        assert_eq!(fs::read_to_string(&codex).unwrap(), prior);
        assert_eq!(
            json!(state.db.get_mcp_server("managed").unwrap()),
            json!(old)
        );
    }
}

#[test]
#[serial_test::serial]
fn prefs499_existing_editor_preserves_residual_files_when_installation_is_unknown() {
    let (_home, state) = setup();
    let path = mcp::live_config_path(McpTargetId::WorkBuddy).unwrap();
    let prior = r#"{"mcpServers":{"managed":{"command":"first"}}}"#;
    config::write_text_file(&path, prior).unwrap();
    let mut old = preference_server();
    old.apps.workbuddy = true;
    state.db.save_mcp_server(&old).unwrap();
    let mut server = old.clone();
    server.server["command"] = json!("second");
    let request = UserConfigWrite::McpUpsert {
        expected: Some(Box::new(McpEditorBaseline {
            original: old.clone(),
            retain_only: vec![],
        })),
        server: server.clone(),
        create_only: false,
    };
    assert!(matches!(
        request.apply(&state, None),
        Err(AppError::Conflict(_))
    ));
    assert_eq!(fs::read_to_string(path).unwrap(), prior);
    assert_eq!(
        json!(state.db.get_mcp_server("managed").unwrap()),
        json!(old)
    );
}

#[test]
#[serial_test::serial]
fn prefs499_existing_editor_requires_the_original_row_before_preview_and_apply() {
    let (_home, state) = setup();
    let original = preference_server();
    let mut edited = original.clone();
    edited.description = Some("stale".into());
    let request = UserConfigWrite::McpUpsert {
        expected: Some(Box::new(McpEditorBaseline {
            original: original.clone(),
            retain_only: vec![],
        })),
        server: edited,
        create_only: false,
    };
    assert!(matches!(request.plan(&state), Err(AppError::Conflict(_))));
    assert!(request.apply(&state, None).is_err());
    assert!(state.db.get_mcp_server("managed").unwrap().is_none());
    state.db.save_mcp_server(&original).unwrap();
    let preview = preview_user_config_write(&state, request.clone()).unwrap();
    let mut newer = original;
    newer.description = Some("newer".into());
    state.db.save_mcp_server(&newer).unwrap();
    assert!(matches!(request.plan(&state), Err(AppError::Conflict(_))));
    assert!(request.apply(&state, Some(&preview)).is_err());
    assert_eq!(
        json!(state.db.get_mcp_server("managed").unwrap()),
        json!(newer)
    );
}

#[test]
#[serial_test::serial]
fn prefs499_existing_editor_preserves_explicit_retained_file_even_if_installed_again() {
    let (_home, state) = setup();
    let _installed = crate::agent_install::mock_configuration_targets(|_| {
        crate::agent_install::InstallationInventoryState::Single
    });
    let path = mcp::live_config_path(McpTargetId::WorkBuddy).unwrap();
    let prior = r#"{"mcpServers":{"managed":{"command":"external"}}}"#;
    config::write_text_file(&path, prior).unwrap();
    let mut original = preference_server();
    original.apps.workbuddy = true;
    state.db.save_mcp_server(&original).unwrap();
    let mut server = original.clone();
    server.server["command"] = json!("second");
    let request = UserConfigWrite::McpUpsert {
        expected: Some(Box::new(McpEditorBaseline {
            original,
            retain_only: vec![McpTargetId::WorkBuddy],
        })),
        server: server.clone(),
        create_only: false,
    };
    changed(&state, request);
    assert_eq!(fs::read_to_string(path).unwrap(), prior);
    assert_eq!(
        json!(state.db.get_mcp_server("managed").unwrap()),
        json!(server)
    );
}

#[test]
#[serial_test::serial]
fn prefs499_writer_and_assignment_contention_cannot_orphan_an_operation_id() {
    use super::super::storage;
    use crate::services::batch_toggle::{recorded::Request, BatchToggleOperation};
    let (_home, state) = setup();
    let path = mcp::live_config_path(McpTargetId::Codex).unwrap();
    config::write_text_file(&path, "# prior\n").unwrap();
    let old = preference_server();
    state.db.save_mcp_server(&old).unwrap();
    let request = Request {
        operation_id: Uuid::new_v4().to_string(),
        target_id: "mcp.bulk".into(),
        operations: vec![BatchToggleOperation {
            id: old.id.clone(),
            target: "codex".into(),
            enabled: true,
            expected_identity: None,
        }],
        preconfigure_only: false,
    };
    let ticket = request.preview(&state).unwrap();
    let first = storage::assignment_lease().unwrap();
    let writer = storage::lease(&storage::directory()).unwrap();
    let prior = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(650));
        drop(writer);
        drop(first);
    });
    let result = request.execute(&state, &ticket);
    prior.join().unwrap();
    let receipt = result.unwrap();
    assert_eq!(receipt.state, ItemState::Failed);
    assert_eq!(request.execute(&state, &ticket).unwrap(), receipt);
    assert_eq!(
        lookup_operation(&request.operation_id).unwrap(),
        Some(receipt)
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "# prior\n");
    assert_eq!(
        json!(state.db.get_mcp_server("managed").unwrap()),
        json!(old)
    );
}

#[test]
#[serial_test::serial]
fn prefs499_grok_first_file_rechecked_under_the_same_user_as_the_snapshot() {
    use crate::agent_install::{
        mock_configuration_targets, InstallationInventoryState as Inventory,
    };
    let (_home, state) = setup();
    let path = mcp::live_config_path(McpTargetId::GrokBuild).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    assert!(!path.exists());
    let probe_path = path.clone();
    let rechecked = std::rc::Rc::new(std::cell::Cell::new(false));
    let check = rechecked.clone();
    // Model a process user distinct from the owner of the interactive profile.
    // Work on an actual initially absent file, with a synthetic identity only.
    let _installed = mock_configuration_targets(move |_| {
        if probe_path.exists() {
            check.set(true);
            if !super::super::USER_SCOPE.get() {
                return Inventory::Unknown;
            }
        }
        Inventory::Single
    });
    let mut server = preference_server();
    server.apps.grokbuild = true;
    let result = UserConfigWrite::McpUpsert {
        server,
        create_only: true,
        expected: None,
    }
    .apply(&state, None);
    assert!(rechecked.get());
    result.unwrap();
    assert!(!super::super::USER_SCOPE.get());
    assert!(fs::read_to_string(&path).unwrap().contains("first"));
    assert!(state.db.get_mcp_server("managed").unwrap().is_some());
}

#[test]
#[serial_test::serial]
fn crud508_config_loss_after_publication_is_reconciled_without_second_write() {
    let (_home, state) = setup();
    for protected in [false, true] {
        let mut p = prompt(if protected { "private" } else { "normal" }, false);
        if protected {
            p.content = "refresh_token=PRIVATE-SENTINEL".into();
        }
        let request = upsert(p);
        let write = preview_user_config_write(&state, request.clone()).unwrap();
        let before = list(None)
            .unwrap()
            .into_iter()
            .map(|entry| entry.snapshot_id)
            .collect::<std::collections::HashSet<_>>();
        receipts::LOSE_CONFIG_RESULT.set(true);
        assert!(request.execute(&state, &write).is_err());
        let reopened = AppState::new(state.db.clone());
        let old = lookup_operation(&write.operation_id).unwrap().unwrap();
        assert_eq!(old.state, ItemState::Confirmed);
        assert_eq!(old.snapshot_id.is_some(), !protected);
        assert_eq!(old.items[0].snapshot_id, old.snapshot_id);
        assert!(!json!(old).to_string().contains("PRIVATE-SENTINEL"));
        assert_eq!(request.execute(&reopened, &write).unwrap(), old);
        assert_eq!(apply(&reopened, request).state, ItemState::Unchanged);
        let added: Vec<_> = list(None)
            .unwrap()
            .into_iter()
            .filter(|entry| !before.contains(&entry.snapshot_id))
            .collect();
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].can_undo, !protected);
        if !protected {
            assert_eq!(Some(&added[0].snapshot_id), old.snapshot_id.as_ref());
        }
    }
}

#[test]
#[serial_test::serial]
fn crud508_config_old_preview_invalid_after_write_and_exact_undo() {
    let (_home, state) = setup();
    let request = upsert(prompt("pending", false));
    let stale = preview_user_config_write(&state, request.clone()).unwrap();
    let id = changed(&state, request.clone());
    restore(&state, &id);
    let history = list(None).unwrap().len();
    assert_eq!(
        request.execute(&state, &stale).unwrap().state,
        ItemState::Conflict
    );
    assert!(!state
        .db
        .get_prompts("claude")
        .unwrap()
        .contains_key("pending"));
    assert_eq!(list(None).unwrap().len(), history);
    changed(&state, request);
}

#[test]
#[serial_test::serial]
fn crud508_config_unpublished_checkpoint_fences_related_actions_only() {
    let (_home, state) = setup();
    let original = upsert(prompt("pending", false));
    let later = upsert(prompt("later", true));
    let stale = preview_user_config_write(&state, later.clone()).unwrap();
    let ticket = preview_user_config_write(&state, original.clone()).unwrap();
    STOP_AFTER_CONFIG_STAGE.set(true);
    assert!(original.execute(&state, &ticket).is_err());
    let reopened = AppState::new(state.db.clone());
    assert_eq!(
        lookup_operation(&ticket.operation_id)
            .unwrap()
            .unwrap()
            .state,
        ItemState::PendingVerification
    );
    assert!(preview_user_config_write(&reopened, later.clone()).is_err());
    assert!(later.apply(&reopened, None).is_err());
    assert_ne!(
        later.execute(&reopened, &stale).unwrap().state,
        ItemState::Confirmed
    );
    assert!(state.db.get_prompts("claude").unwrap().is_empty());
    let other = UserConfigWrite::PromptUpsert {
        app: AppType::Codex,
        id: "other".into(),
        prompt: prompt("other", false),
    };
    changed(&reopened, other);
}

#[test]
#[serial_test::serial]
fn crud508_config_interruption_also_fences_assignments_on_that_definition() {
    use crate::services::batch_toggle::{recorded::Request, BatchToggleOperation};
    let (_home, state) = setup();
    let path = mcp::live_config_path(McpTargetId::Codex).unwrap();
    config::write_text_file(&path, "# prior\n").unwrap();
    state.db.save_mcp_server(&preference_server()).unwrap();
    let deletion = UserConfigWrite::McpDelete {
        id: "managed".into(),
    };
    let ticket = preview_user_config_write(&state, deletion.clone()).unwrap();
    let assignment = Request {
        operation_id: Uuid::new_v4().to_string(),
        target_id: "mcp.bulk".into(),
        operations: vec![BatchToggleOperation {
            id: "managed".into(),
            target: "codex".into(),
            enabled: true,
            expected_identity: None,
        }],
        preconfigure_only: false,
    };
    let prior = assignment.preview(&state).unwrap();
    STOP_AFTER_CONFIG_STAGE.set(true);
    assert!(deletion.execute(&state, &ticket).is_err());
    let reopened = AppState::new(state.db.clone());
    let blocked = assignment.preview(&reopened).is_err();
    let old = McpService::toggle_target(&reopened, "managed", McpTargetId::Codex, true);
    let prevented = assignment.execute(&reopened, &prior).is_err()
        || lookup_operation(&prior.operation_id)
            .unwrap()
            .is_some_and(|r| r.confirmed_net_changed_count == 0);
    assert!(
        blocked && old.is_err() && prevented,
        "preview blocked={blocked}, legacy blocked={}, prior refused={prevented}",
        old.is_err()
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "# prior\n");
}

fn prompt_round_trip(state: &AppState) -> [String; 3] {
    let first = prompt("first", true);
    let initial = changed(state, upsert(first.clone()));
    let switched = changed(state, upsert(prompt("second", true)));
    let returned = changed(
        state,
        UserConfigWrite::PromptEnable {
            app: AppType::Claude,
            id: first.id.clone(),
        },
    );
    let rows = state.db.get_prompts("claude").unwrap();
    assert_eq!(json!(rows[&first.id]), json!(first));
    assert!(!rows["second"].enabled);
    let path = prompt_file_path(&AppType::Claude).unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), first.content);
    [initial, switched, returned]
}

fn library_mcp_round_trip(state: &AppState) -> [String; 3] {
    let original = preference_server();
    let mut renamed = original.clone();
    renamed.name = "Renamed".into();
    let save = |server: &McpServer, previous: Option<&McpServer>| {
        let request = UserConfigWrite::McpUpsert {
            server: server.clone(),
            create_only: previous.is_none(),
            expected: previous.map(|before| {
                Box::new(McpEditorBaseline {
                    original: before.clone(),
                    retain_only: vec![],
                })
            }),
        };
        assert!(request.plan(state).unwrap().record.paths.is_empty());
        changed(state, request)
    };
    let initial = save(&original, None);
    let edited = save(&renamed, Some(&original));
    let returned = save(&original, Some(&renamed));
    assert_eq!(
        json!(state.db.get_mcp_server(&original.id).unwrap()),
        json!(original)
    );
    [initial, edited, returned]
}

fn assert_older_undo_blocked(state: &AppState, id: &str) {
    let domain = ManagedSnapshotDomain(state);
    let conflict = undo(id, false, None, &domain).unwrap();
    assert_eq!(conflict.status, "conflict");
    let forced = undo(id, true, Some(&conflict.conflict_paths), &domain).unwrap();
    assert_eq!(forced.status, "conflict");
    let history = list(None).unwrap();
    assert!(history
        .iter()
        .find(|row| row.snapshot_id == id)
        .unwrap()
        .undone_at
        .is_none());
}

#[test]
#[serial_test::serial]
fn crud508_review_old_prompt_undo_cannot_delete_newer_same_value_activation() {
    let (_home, state) = setup();
    let [initial, ..] = prompt_round_trip(&state);
    let before = json!(state.db.get_prompts("claude").unwrap());
    let path = prompt_file_path(&AppType::Claude).unwrap();
    let live = fs::read(&path).unwrap();
    assert_older_undo_blocked(&state, &initial);
    assert_eq!(json!(state.db.get_prompts("claude").unwrap()), before);
    assert_eq!(fs::read(path).unwrap(), live);
}

#[test]
#[serial_test::serial]
fn crud508_review_old_mcp_undo_cannot_delete_newer_library_only_definition() {
    let (_home, state) = setup();
    let [initial, ..] = library_mcp_round_trip(&state);
    let before = json!(state.db.mcp_image("managed").unwrap());
    assert_older_undo_blocked(&state, &initial);
    assert_eq!(json!(state.db.mcp_image("managed").unwrap()), before);
}

#[test]
#[serial_test::serial]
fn crud508_review_reverse_undo_ignores_unrelated_disabled_draft() {
    let (_home, state) = setup();
    let [initial, switched, returned] = prompt_round_trip(&state);
    let [created, edited, renamed_back] = library_mcp_round_trip(&state);
    let unrelated = prompt("draft", false);
    let draft = changed(&state, upsert(unrelated.clone()));
    let path = prompt_file_path(&AppType::Claude).unwrap();

    restore(&state, &returned);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        prompt("second", true).content
    );
    restore(&state, &switched);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        prompt("first", true).content
    );
    restore(&state, &initial);
    assert!(!path.exists());
    restore(&state, &renamed_back);
    assert_eq!(
        state.db.get_mcp_server("managed").unwrap().unwrap().name,
        "Renamed"
    );
    restore(&state, &edited);
    assert_eq!(
        json!(state.db.get_mcp_server("managed").unwrap()),
        json!(preference_server())
    );
    restore(&state, &created);
    assert!(state.db.get_mcp_server("managed").unwrap().is_none());

    let rows = state.db.get_prompts("claude").unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(json!(rows["draft"]), json!(unrelated));
    restore(&state, &draft);
    assert!(state.db.get_prompts("claude").unwrap().is_empty());
}

#[test]
#[serial_test::serial]
fn crud508_review_fully_compensated_prompt_has_durable_unwritten_receipt() {
    use crate::services::batch_toggle::recorded::lookup;
    let (_home, state) = setup();
    changed(&state, upsert(prompt("original", true)));
    let path = prompt_file_path(&AppType::Claude).unwrap();
    let before = fs::read(&path).unwrap();
    let rows = json!(state.db.get_prompts("claude").unwrap());
    let history = json!(list(None).unwrap());
    let request = upsert(prompt("refused", true));
    let write = preview_user_config_write(&state, request.clone()).unwrap();
    state.db.reject_prompt_state_for_test("refused", true, true);
    let reply = request.execute(&state, &write).unwrap();
    state
        .db
        .reject_prompt_state_for_test("refused", true, false);
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(json!(state.db.get_prompts("claude").unwrap()), rows);
    assert_eq!(json!(list(None).unwrap()), history);

    let reopened = AppState::new(state.db.clone());
    let record = lookup(&reopened, &write.operation_id, false)
        .unwrap()
        .unwrap();
    let stored = lookup_operation(&write.operation_id).unwrap().unwrap();
    assert_eq!(record, json!(stored));
    assert_eq!(stored, reply);
    assert!(matches!(
        stored.state,
        ItemState::Failed | ItemState::Conflict
    ));
    assert_eq!(stored.items[0].state, stored.state);
    assert!(!stored.items[0].committed);
    assert_eq!(stored.confirmed_net_changed_count, 0);
    assert_eq!(stored.pending_verification_count, 0);
    assert!(stored.snapshot_id.is_none());
    assert_eq!(request.execute(&reopened, &write).unwrap(), stored);
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(json!(reopened.db.get_prompts("claude").unwrap()), rows);
    assert_eq!(json!(list(None).unwrap()), history);
    changed(&reopened, request);
    assert_eq!(
        lookup_operation(&write.operation_id).unwrap().unwrap(),
        stored
    );
}

#[test]
#[serial_test::serial]
fn crud508_review_dao_refusal_with_intervening_prompt_write_stays_unverified() {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    use std::sync::atomic::{AtomicBool, Ordering};

    let (_home, state) = setup();
    changed(&state, upsert(prompt("original", true)));
    let path = prompt_file_path(&AppType::Claude).unwrap();
    let before = json!(state.db.get_prompts("claude").unwrap());
    let next = prompt("refused", true);
    let request = upsert(next.clone());
    let write = preview_user_config_write(&state, request.clone()).unwrap();
    state.db.reject_prompt_state_for_test(&next.id, true, true);

    // Insert is prepared after the intended bytes reached disk. Change them
    // there, before the same rejecting trigger as the fully compensated case.
    const EXTERNAL: &[u8] = b"independent third version";
    let observed = Arc::new(AtomicBool::new(false));
    let changed_file = observed.clone();
    let live = path.clone();
    state
        .db
        .conn
        .lock()
        .unwrap()
        .authorizer(Some(move |ctx: AuthContext<'_>| {
            if matches!(
                ctx.action,
                AuthAction::Insert {
                    table_name: "prompts"
                }
            ) && fs::read(&live).is_ok_and(|bytes| bytes == next.content.as_bytes())
                && fs::write(&live, EXTERNAL).is_ok()
            {
                changed_file.store(true, Ordering::SeqCst);
            }
            Authorization::Allow
        }));
    let reply = request.execute(&state, &write).unwrap();
    state
        .db
        .conn
        .lock()
        .unwrap()
        .authorizer(None::<fn(AuthContext<'_>) -> Authorization>);
    assert!(observed.load(Ordering::SeqCst));
    assert_eq!(fs::read(&path).unwrap(), EXTERNAL);
    assert_eq!(json!(state.db.get_prompts("claude").unwrap()), before);
    assert_eq!(reply.state, ItemState::PendingVerification);
    assert_eq!(reply.pending_verification_count, 1);
    assert_eq!(reply.confirmed_net_changed_count, 0);
    assert_eq!(
        lookup_operation(&write.operation_id).unwrap().unwrap(),
        reply
    );
    state
        .db
        .reject_prompt_state_for_test("refused", true, false);
    let reopened = AppState::new(state.db.clone());
    assert_eq!(request.execute(&reopened, &write).unwrap(), reply);
    assert_eq!(fs::read(path).unwrap(), EXTERNAL);
    assert_eq!(json!(reopened.db.get_prompts("claude").unwrap()), before);
}

fn edit_prompt_over_external_file(state: &AppState, external: &str) -> String {
    let original = prompt("active", true);
    let first = changed(state, upsert(original.clone()));
    let path = prompt_file_path(&AppType::Claude).unwrap();
    fs::write(&path, external).unwrap();
    let mut edit = original.clone();
    edit.name = "A new title".into();
    let reply = apply(state, upsert(edit));
    assert!(matches!(
        reply.state,
        ItemState::Conflict | ItemState::Failed
    ));
    assert_eq!(reply.confirmed_net_changed_count, 0);
    assert!(reply.snapshot_id.is_none());
    assert_eq!(fs::read_to_string(path).unwrap(), external);
    let rows = state.db.get_prompts("claude").unwrap();
    assert_eq!(json!(rows[&original.id]), json!(original));
    first
}

#[test]
#[serial_test::serial]
fn crud508_review_external_rotating_prompt_is_never_copied_to_library_or_history() {
    use super::super::{as_user, private_image, storage};
    let (_home, state) = setup();
    const EXTERNAL: &str = "refresh_token=PRIVATE-SENTINEL-EXTERNAL";
    assert!(private_image::rotating(EXTERNAL.as_bytes()));
    let first = edit_prompt_over_external_file(&state, EXTERNAL);
    let path = prompt_file_path(&AppType::Claude).unwrap();
    // Include unpublished rows as well. Only the initial activation may have
    // a recovery image for this path, whose preimage was an absent file.
    let copies = as_user(|| {
        let db = storage::reader(&storage::directory())?.unwrap();
        Ok(db.query_row(
            "SELECT COUNT(*) FROM files WHERE path=?1 AND id<>?2",
            [path.to_str().unwrap(), first.as_str()],
            |row| row.get::<_, i64>(0),
        )?)
    })
    .unwrap();
    assert_eq!(copies, 0);
    assert!(!json!(list(None).unwrap()).to_string().contains(EXTERNAL));
    let rows = state.db.get_prompts("claude").unwrap();
    assert!(!rows.values().any(|row| row.content.contains(EXTERNAL)));
    assert_eq!(rows.len(), 1);
}

#[test]
#[serial_test::serial]
fn crud508_review_ordinary_external_prompt_keeps_a_single_inactive_backup() {
    let (_home, state) = setup();
    let external = "A user edit outside the application";
    edit_prompt_over_external_file(&state, external);
    let rows = state.db.get_prompts("claude").unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows
        .values()
        .any(|row| { row.id.starts_with("backup-") && !row.enabled && row.content == external }));
}

#[test]
#[serial_test::serial]
fn crud508_interrupted_operations_remain_reviewable_beyond_normal_retention() {
    let (_home, state) = setup();
    let request = upsert(prompt("interrupted", true));
    let ticket = preview_user_config_write(&state, request.clone()).unwrap();
    STOP_AFTER_CONFIG_STAGE.set(true);
    assert!(request.execute(&state, &ticket).is_err());
    let newest = list(Some(1)).unwrap().remove(0);
    let original = json!(newest);
    for n in 0..31 {
        let p = prompt(&format!("other-{n}"), false);
        changed(
            &state,
            UserConfigWrite::PromptUpsert {
                app: AppType::Codex,
                id: p.id.clone(),
                prompt: p,
            },
        );
    }
    let rows = list(None).unwrap();
    let present = rows
        .iter()
        .any(|entry| entry.snapshot_id == newest.snapshot_id);
    assert!(
        present && original["interrupted"] == true && !newest.can_undo,
        "review available={present}, marked={}, can undo={}",
        original["interrupted"],
        newest.can_undo
    );
    assert_eq!(
        lookup_operation(&ticket.operation_id)
            .unwrap()
            .unwrap()
            .state,
        ItemState::PendingVerification
    );
    assert!(preview_user_config_write(&state, request).is_err());
}

#[test]
#[serial_test::serial]
fn crud508_interrupted_review_cannot_force_undo_or_accept_changed_bytes() {
    let (_home, state) = setup();
    let old = upsert(prompt("old", true));
    let ticket = preview_user_config_write(&state, old.clone()).unwrap();
    STOP_AFTER_CONFIG_STAGE.set(true);
    assert!(old.execute(&state, &ticket).is_err());
    let entry = list(Some(1)).unwrap().remove(0);
    let id = &entry.snapshot_id;
    assert_eq!(entry.interrupted, Some(true));
    assert!(!entry.can_undo);
    assert!(undo(id, true, None, &ManagedSnapshotDomain(&state)).is_err());
    let before = preview_interrupted_config(&state, id).unwrap();
    assert_eq!(before["filesChanged"], false);
    assert_eq!(before["databaseChanged"], false);
    let path = prompt_file_path(&AppType::Claude).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "external-private-sentinel").unwrap();
    assert!(keep_interrupted_config(&state, id, before["reviewId"].as_str().unwrap()).is_err());
    assert!(preview_user_config_write(&state, old.clone()).is_err());
    let second = preview_interrupted_config(&state, id).unwrap();
    assert_eq!(second["filesChanged"], true);
    assert_ne!(second["reviewId"], before["reviewId"]);
    state
        .db
        .save_prompt("claude", &prompt("old", false))
        .unwrap();
    assert!(keep_interrupted_config(&state, id, second["reviewId"].as_str().unwrap()).is_err());
    let final_review = preview_interrupted_config(&state, id).unwrap();
    assert_eq!(final_review["databaseChanged"], true);
    assert!(!final_review.to_string().contains("sentinel"));
    let token = final_review["reviewId"].as_str().unwrap();
    let rows = json!(state.db.get_prompts("claude").unwrap());
    assert_eq!(
        keep_interrupted_config(&state, id, token).unwrap(),
        json!({"snapshotId":id,"status":"kept"})
    );
    assert!(keep_interrupted_config(&state, id, token).is_err());
    assert!(preview_interrupted_config(&state, id).is_err());
    assert_eq!(json!(state.db.get_prompts("claude").unwrap()), rows);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "external-private-sentinel"
    );
    let kept = list(Some(1)).unwrap().remove(0);
    assert_eq!(kept.interrupted, None);
    assert!(!kept.can_undo);
    assert!(preview_user_config_write(&state, old.clone()).is_ok());
    assert_eq!(
        old.execute(&state, &ticket).unwrap().state,
        ItemState::PendingVerification
    );
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "external-private-sentinel"
    );
}

#[test]
#[serial_test::serial]
fn crud508_interrupted_protected_mcp_uses_only_its_own_current_review() {
    let (_home, state) = setup();
    let mut server = preference_server();
    server.server = json!({"command":"echo","env":{"refresh_token":"PRIVATE-SENTINEL"}});
    state.db.save_mcp_server(&server).unwrap();
    let request = UserConfigWrite::McpDelete {
        id: server.id.clone(),
    };
    let write = preview_user_config_write(&state, request.clone()).unwrap();
    STOP_AFTER_CONFIG_STAGE.set(true);
    assert!(request.execute(&state, &write).is_err());
    let id = list(Some(1)).unwrap().remove(0).snapshot_id;
    let review = preview_interrupted_config(&state, &id).unwrap();
    assert!(!review.to_string().contains("PRIVATE-SENTINEL"));
    assert!(keep_interrupted_config(&state, &id, &Uuid::new_v4().to_string()).is_err());
    assert!(request.apply(&state, None).is_err());
    let token = review["reviewId"].as_str().unwrap();
    assert!(keep_interrupted_config(&state, &Uuid::new_v4().to_string(), token).is_err());
    keep_interrupted_config(&state, &id, token).unwrap();
    assert_eq!(
        json!(state.db.get_mcp_server(&server.id).unwrap()),
        json!(server)
    );
    assert!(preview_user_config_write(&state, request).is_ok());
}

fn stop_config_write(state: &AppState, request: UserConfigWrite) -> String {
    let ticket = preview_user_config_write(state, request.clone()).unwrap();
    STOP_AFTER_CONFIG_STAGE.set(true);
    assert!(request.execute(state, &ticket).is_err());
    list(Some(1)).unwrap().remove(0).snapshot_id
}

fn accept_stopped(state: &AppState, id: &str) {
    let review = preview_interrupted_config(state, id).unwrap();
    keep_interrupted_config(state, id, review["reviewId"].as_str().unwrap()).unwrap();
}

#[test]
#[serial_test::serial]
fn crud508_boundary_capture_without_checkpoint_cannot_offer_undo() {
    let (_home, state) = setup();
    let path = prompt_file_path(&AppType::Claude).unwrap();
    config::write_text_file(&path, "before").unwrap();
    let mut draft = SnapshotDraft::capture(
        "prompt.upsert",
        "prompt",
        vec!["claude".into()],
        vec![path.clone()],
    )
    .unwrap();
    let id = draft.staged_id();
    draft.preserve_staged();
    drop(draft);
    config::write_text_file(&path, "external").unwrap();
    assert!(!list(None).unwrap().iter().any(|row| row.snapshot_id == id));
    assert!(undo(&id, true, None, &ManagedSnapshotDomain(&state)).is_err());
    super::super::as_user(|| {
        use super::super::storage;
        let db = storage::reader(&storage::directory())?.unwrap();
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM history WHERE id=?", [&id], |r| r
                .get::<_, i64>(0))?,
            0
        );
        Ok(())
    })
    .unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), "external");
}

#[test]
#[serial_test::serial]
fn crud508_boundary_kept_unrelated_draft_does_not_block_undo() {
    let (_home, state) = setup();
    let earlier = changed(&state, upsert(prompt("earlier", false)));
    let later = stop_config_write(&state, upsert(prompt("other", false)));
    accept_stopped(&state, &later);
    restore(&state, &earlier);
}

#[test]
#[serial_test::serial]
fn crud508_boundary_kept_same_draft_still_blocks_undo() {
    let (_home, state) = setup();
    let earlier = changed(&state, upsert(prompt("earlier", false)));
    let mut edited = prompt("earlier", false);
    edited.content = "next".into();
    let later = stop_config_write(&state, upsert(edited));
    accept_stopped(&state, &later);
    assert_eq!(
        undo(&earlier, true, None, &ManagedSnapshotDomain(&state))
            .unwrap()
            .status,
        "conflict"
    );
}

#[test]
#[serial_test::serial]
fn crud508_boundary_exclusion_word_in_public_identifier_cannot_strand_review() {
    let (_home, state) = setup();
    let id = stop_config_write(&state, upsert(prompt("refresh-token-helper", false)));
    accept_stopped(&state, &id);
}

#[test]
#[serial_test::serial]
fn crud508_boundary_assignment_issued_before_keep_must_be_previewed_again() {
    use crate::services::batch_toggle::{recorded::Request, BatchToggleOperation};
    for preconfigure_only in [false, true] {
        let (_home, state) = setup();
        let path = mcp::live_config_path(McpTargetId::Codex).unwrap();
        config::write_text_file(&path, "# prior\n").unwrap();
        state.db.save_mcp_server(&preference_server()).unwrap();
        let assignment = Request {
            operation_id: Uuid::new_v4().to_string(),
            target_id: "mcp.bulk".into(),
            operations: vec![BatchToggleOperation {
                id: "managed".into(),
                target: "codex".into(),
                enabled: true,
                expected_identity: None,
            }],
            preconfigure_only,
        };
        let prior = assignment.preview(&state).unwrap();
        let id = stop_config_write(
            &state,
            UserConfigWrite::McpDelete {
                id: "managed".into(),
            },
        );
        accept_stopped(&state, &id);
        let result = assignment.execute(&state, &prior);
        assert!(result.is_err() || result.unwrap().confirmed_net_changed_count == 0);
        assert_eq!(fs::read_to_string(path).unwrap(), "# prior\n");
        let fresh = Request {
            operation_id: Uuid::new_v4().to_string(),
            ..assignment
        };
        let ticket = fresh.preview(&state).unwrap();
        assert_eq!(
            fresh
                .execute(&state, &ticket)
                .unwrap()
                .confirmed_net_changed_count,
            1
        );
    }
}

#[test]
#[serial_test::serial]
fn crud508_boundary_missing_review_index_never_downgrades_staged_config() {
    use super::super::{as_user, storage};
    for sql in [
        "DELETE FROM config_reviews",
        "DROP TABLE config_reviews; ALTER TABLE config_heads DROP COLUMN pending",
    ] {
        let (_home, state) = setup();
        let request = upsert(prompt("interrupted", true));
        let id = stop_config_write(&state, request.clone());
        as_user(|| {
            let lease = storage::lease(&storage::directory())?;
            let db = storage::writer(&lease)?;
            db.execute_batch(sql)?;
            db.execute_batch("COMMIT")?;
            Ok(())
        })
        .unwrap();
        let entry = list(Some(1)).unwrap().remove(0);
        assert_eq!(entry.interrupted, Some(true));
        assert!(!entry.can_undo);
        assert!(undo(&id, true, None, &ManagedSnapshotDomain(&state)).is_err());
        assert!(preview_user_config_write(&state, request.clone()).is_err());
        accept_stopped(&state, &id);
        assert!(preview_user_config_write(&state, request).is_ok());
    }
}

#[test]
#[serial_test::serial]
fn crud508_boundary_unrelated_excluded_draft_has_proven_ownership() {
    let (_home, state) = setup();
    let earlier = changed(&state, upsert(prompt("earlier", false)));
    let mut other = prompt("other", false);
    other.content = "refresh_token=PRIVATE-SENTINEL".into();
    let receipt = apply(&state, upsert(other));
    assert_eq!(receipt.state, ItemState::Confirmed);
    assert!(receipt.snapshot_id.is_none());
    restore(&state, &earlier);
}

// Leave the OS lease and transaction guards held when the writer exits.
// Discard the acknowledgement response in a second process. Only the disk
// state and synthetic history key can carry over to the final observer.
#[test]
#[serial_test::serial]
fn crud508_boundary_config_review_across_process_exit() {
    use std::{env, process::Command, sync::Mutex};
    const PHASE: &str = "FYAGENT_CONFIG_REVIEW_TEST_PHASE";
    const PREFIX: &str = "fyagent-config-review-";
    if let Ok(phase) = env::var(PHASE) {
        let home = PathBuf::from(env::var_os("FYAGENT_TEST_HOME").unwrap());
        assert_eq!(home.parent(), Some(env::temp_dir().as_path()));
        assert!(home
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with(PREFIX));
        assert!(matches!(phase.as_str(), "stage" | "recover" | "observed"));
        super::super::register_assignment_test_home(&home).unwrap();
        let _guard = config::TestHomeGuard::set(&home);
        assert_eq!(config::get_app_config_dir(), home.join(".fyagent"));
        let dir = config::get_app_config_dir();
        let mut db = Database::memory().unwrap();
        let mut flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE;
        if phase == "stage" {
            fs::create_dir_all(&dir).unwrap();
            flags |= rusqlite::OpenFlags::SQLITE_OPEN_CREATE;
        }
        db.conn = Mutex::new(
            rusqlite::Connection::open_with_flags(dir.join("fyagent.db"), flags).unwrap(),
        );
        if phase == "stage" {
            db.create_tables().unwrap();
            db.ensure_route_incarnation().unwrap();
        }
        let state = AppState::new(Arc::new(db));
        let path = prompt_file_path(&AppType::Claude).unwrap();
        assert!(path.starts_with(&home));
        let request = upsert(prompt("fixture", true));
        if phase == "stage" {
            let ticket = preview_user_config_write(&state, request.clone()).unwrap();
            fs::write(home.join("ticket"), serde_json::to_vec(&ticket).unwrap()).unwrap();
            EXIT_AFTER_CONFIG_STAGE.set(true);
            let _ = request.execute(&state, &ticket);
            panic!("writer did not reach the durable checkpoint");
        }
        let ticket: WriteRequest =
            serde_json::from_slice(&fs::read(home.join("ticket")).unwrap()).unwrap();
        let rows = list(None).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].can_undo);
        let id = &rows[0].snapshot_id;
        if phase == "recover" {
            assert_eq!(rows[0].interrupted, Some(true));
            assert!(preview_user_config_write(&state, request.clone()).is_err());
            assert!(!path.exists());
            config::write_text_file(&path, "outside").unwrap();
            let result = preview_interrupted_config(&state, id).unwrap();
            assert_eq!(result["filesChanged"], true);
            assert_eq!(result["databaseChanged"], false);
            keep_interrupted_config(&state, id, result["reviewId"].as_str().unwrap()).unwrap();
            std::process::exit(87);
        }
        assert_eq!(rows[0].interrupted, None);
        assert!(preview_interrupted_config(&state, id).is_err());
        assert!(preview_user_config_write(&state, request.clone()).is_ok());
        assert_eq!(
            request.execute(&state, &ticket).unwrap().state,
            ItemState::PendingVerification
        );
        assert!(state.db.get_prompts("claude").unwrap().is_empty());
        assert_eq!(fs::read_to_string(path).unwrap(), "outside");
        fs::write(home.join("checked"), b"yes").unwrap();
        return;
    }
    let name = concat!(
        module_path!(),
        "::crud508_boundary_config_review_across_process_exit"
    )
    .split_once("::")
    .unwrap()
    .1;
    let root = tempfile::Builder::new().prefix(PREFIX).tempdir().unwrap();
    let home = root.path();
    for (phase, expected) in [("stage", 86), ("recover", 87), ("observed", 0)] {
        let output = Command::new(env::current_exe().unwrap())
            .args(["--exact", name, "--test-threads=1"])
            .current_dir(home)
            .env("FYAGENT_TEST_HOME", home)
            .env("HOME", home)
            .env("USERPROFILE", home)
            .env(PHASE, phase)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(expected),
            "{phase}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(fs::read(home.join("checked")).unwrap(), b"yes");
}

#[test]
#[serial_test::serial]
fn crud508_boundary_review_binds_backup_created_before_prompt_write() {
    let (_home, state) = setup();
    let path = prompt_file_path(&AppType::Claude).unwrap();
    config::write_text_file(&path, "outside").unwrap();
    let next = prompt("first", true);
    let id = stop_config_write(&state, upsert(next.clone()));
    // Reproduce the actual independent backup write with the business-row
    // transition refused. The file is restored, the disabled backup remains.
    assert!(PromptService::commit_snapshot(
        &state,
        &AppType::Claude,
        &path,
        Some(b"outside"),
        None,
        &next,
        || Err(invalid())
    )
    .is_err());
    assert_eq!(fs::read(&path).unwrap(), b"outside");
    let rows = state.db.get_prompts("claude").unwrap();
    assert_eq!(rows.len(), 1);
    let backup = rows.values().next().unwrap();
    assert!(!backup.enabled && backup.id.starts_with("backup-"));
    let review = preview_interrupted_config(&state, &id).unwrap();
    assert_eq!(review["filesChanged"], false);
    assert_eq!(review["databaseChanged"], true);
    state.db.delete_prompt("claude", &backup.id).unwrap();
    assert!(keep_interrupted_config(&state, &id, review["reviewId"].as_str().unwrap()).is_err());
    accept_stopped(&state, &id);
}

#[test]
#[serial_test::serial]
fn crud508_boundary_review_binds_both_opencode_config_paths() {
    let (_home, state) = setup();
    let original = mcp::live_config_path(McpTargetId::OpenCode).unwrap();
    assert!(original.ends_with("opencode.json"));
    let preferred = original.with_file_name("opencode.jsonc");
    config::write_text_file(&original, "{}").unwrap();
    let mut server = preference_server();
    server.apps.opencode = true;
    state.db.save_mcp_server(&server).unwrap();
    let id = stop_config_write(&state, UserConfigWrite::McpDelete { id: server.id });
    config::write_text_file(&preferred, "// switched\n{}").unwrap();
    assert_eq!(
        mcp::live_config_path(McpTargetId::OpenCode).unwrap(),
        preferred
    );
    let review = preview_interrupted_config(&state, &id).unwrap();
    assert_eq!(review["filesChanged"], true);
    fs::write(&original, "{ }").unwrap();
    assert!(keep_interrupted_config(&state, &id, review["reviewId"].as_str().unwrap()).is_err());
    let second = preview_interrupted_config(&state, &id).unwrap();
    fs::write(&preferred, "// switched twice\n{}").unwrap();
    assert!(keep_interrupted_config(&state, &id, second["reviewId"].as_str().unwrap()).is_err());
    accept_stopped(&state, &id);
    assert_eq!(fs::read(&original).unwrap(), b"{ }");
    assert_eq!(fs::read(&preferred).unwrap(), b"// switched twice\n{}");
}

fn acknowledged_assignment(
    state: &AppState,
    id: &str,
    preconfigure_only: bool,
    enabled: bool,
) -> String {
    use crate::services::batch_toggle::{
        recorded::{acknowledge, delivery_id, Request},
        BatchToggleOperation,
    };
    let request = Request {
        operation_id: Uuid::new_v4().to_string(),
        target_id: "mcp.bulk".into(),
        operations: vec![BatchToggleOperation {
            id: id.into(),
            target: "codex".into(),
            enabled,
            expected_identity: None,
        }],
        preconfigure_only,
    };
    let ticket = request.preview(state).unwrap();
    let receipt = request.execute(state, &ticket).unwrap();
    let reviewed = acknowledge(state, &ticket.operation_id, None).unwrap();
    acknowledge(state, &ticket.operation_id, Some(&delivery_id(&reviewed))).unwrap();
    receipt.snapshot_id.unwrap()
}

fn check_interrupted_undo(preconfigure_only: bool) {
    let (_home, state) = setup();
    let path = mcp::live_config_path(McpTargetId::Codex).unwrap();
    config::write_text_file(&path, "# prior\n").unwrap();
    let mut server = preference_server();
    state.db.save_mcp_server(&server).unwrap();
    server.id = "other".into();
    server.name = "another".into();
    state.db.save_mcp_server(&server).unwrap();
    let independent = acknowledged_assignment(&state, "other", true, true);
    if !preconfigure_only {
        acknowledged_assignment(&state, "managed", false, true);
    }
    let previous = acknowledged_assignment(&state, "managed", preconfigure_only, preconfigure_only);
    let before = json!(state.db.mcp_image("managed").unwrap());
    let file = fs::read(&path).unwrap();
    let id = stop_config_write(
        &state,
        UserConfigWrite::McpDelete {
            id: "managed".into(),
        },
    );
    restore(&state, &independent);
    for force in [false, true] {
        let attempted = undo(&previous, force, None, &ManagedSnapshotDomain(&state));
        assert!(attempted.is_err() || attempted.unwrap().status == "conflict");
        assert_eq!(before, json!(state.db.mcp_image("managed").unwrap()));
        assert_eq!(file, fs::read(&path).unwrap());
    }
    accept_stopped(&state, &id);
    restore(&state, &previous);
}

#[test]
#[serial_test::serial]
fn crud508_pending_config_blocks_older_preference_undo() {
    check_interrupted_undo(true);
}

#[test]
#[serial_test::serial]
fn crud508_pending_config_blocks_older_live_assignment_undo() {
    check_interrupted_undo(false);
}

#[test]
#[serial_test::serial]
fn crud508_config_write_undo_hard_refuses_after_database_incarnation_rotation() {
    let (_home, state) = setup();
    let domain = ManagedSnapshotDomain(&state);
    let path = prompt_file_path(&AppType::Claude).unwrap();
    let p = prompt("incarnation-bound", true);
    let id = changed(&state, upsert(p.clone()));
    assert_eq!(fs::read_to_string(&path).unwrap(), p.content);

    // Simulate a whole-DB restore at the same path rotating ROUTE_INCARNATION.
    let rotated = Uuid::new_v4().to_string();
    state
        .db
        .conn
        .lock()
        .unwrap()
        .execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            [Database::ROUTE_INCARNATION, rotated.as_str()],
        )
        .unwrap();

    // ManagedSnapshotDomain forwards ConfigWriteDomain::verify_database_binding and
    // hard-refuses undo (Err(Conflict)) instead of looping a conflict prompt.
    assert!(matches!(
        undo(&id, false, None, &domain),
        Err(AppError::Conflict(_))
    ));
    assert!(matches!(
        undo(&id, true, None, &domain),
        Err(AppError::Conflict(_))
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), p.content);
    assert!(state.db.get_prompts("claude").unwrap().contains_key(&p.id));
}
