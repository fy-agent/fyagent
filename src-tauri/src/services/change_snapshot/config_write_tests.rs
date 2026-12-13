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
        let before = list(None).unwrap().len();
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
        assert_eq!(list(None).unwrap().len(), before + 1);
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
