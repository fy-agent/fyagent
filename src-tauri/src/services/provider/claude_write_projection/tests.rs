#![cfg(test)]
use super::*;
use crate::{
    app_config::{McpApps, McpServer},
    database::Database,
};
use serial_test::serial;
use std::sync::Arc;

struct Home {
    root: tempfile::TempDir,
    env: Vec<(&'static str, Option<std::ffi::OsString>)>,
    settings: Option<crate::settings::AppSettings>,
}
impl Home {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let scratch = root.path().join("scratch");
        fs::create_dir(&scratch).unwrap();
        let mut home = Self {
            root,
            env: Vec::new(),
            settings: None,
        };
        for (name, value) in [
            ("FYAGENT_TEST_HOME", home.root.path()),
            ("HOME", home.root.path()),
            ("USERPROFILE", home.root.path()),
            ("LOCALAPPDATA", scratch.as_path()),
            ("TMPDIR", scratch.as_path()),
            ("TEMP", scratch.as_path()),
            ("TMP", scratch.as_path()),
        ] {
            home.env.push((name, std::env::var_os(name)));
            std::env::set_var(name, value);
        }
        assert!(crate::app_store::get_app_config_dir_override().is_none());
        home.settings = Some(crate::settings::get_settings());
        crate::settings::update_settings(crate::settings::AppSettings::default()).unwrap();
        for path in [
            config::get_home_dir(),
            config::get_app_config_dir(),
            config::get_user_temp_dir(),
            config::get_claude_settings_path(),
            config::get_claude_mcp_path(),
        ] {
            assert!(path.starts_with(home.root.path()));
        }
        home
    }
    fn state(&self) -> AppState {
        AppState::new(Arc::new(Database::memory().unwrap()))
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        if let Some(settings) = self.settings.take() {
            let _ = crate::settings::update_settings(settings);
        }
        for (name, previous) in self.env.drain(..).rev() {
            match previous {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}
fn provider() -> Provider {
    Provider::with_id(
        QUICK_SETUP_CLAUDE_PROVIDER_ID.into(),
        "Fixture".into(),
        json!({"env":{"ANTHROPIC_BASE_URL":"https://claude.example.test", "ANTHROPIC_AUTH_TOKEN":"fixture-private-key", "ANTHROPIC_MODEL":"fixture-model"}}),
        None,
    )
}
fn server(enabled: bool) -> McpServer {
    McpServer {
        id: "managed".into(),
        name: "Managed".into(),
        server: json!({"command":"npx", "args":["-y", "fixture-mcp"], "name":"strip-ui"}),
        apps: McpApps {
            claude: enabled,
            ..Default::default()
        },
        description: None,
        homepage: None,
        docs: None,
        tags: vec![],
    }
}
fn seed_root() -> Value {
    json!({"unknownRoot":{"keep":true}, "mcpServers":{"unmanaged":{"command":"npx", "args":["untouched"], "name":"native-user-name", "id":"native-id", "tags":["native"], "extension":{"keep":true}}, "managed":{"command":"old-command"}}})
}
fn apply(state: &AppState, preview: ClaudeQuickSetupPreview) -> ClaudeQuickSetupOutcome {
    ProviderService::apply_claude_quick_setup_preview(
        state,
        ClaudeQuickSetupApplyRequest {
            preview_id: preview.preview_id,
        },
    )
}

#[test]
#[serial]
fn source512_claude_batch_binds_the_root_file_and_assignment() {
    use super::super::batch_setup::*;
    let _installed = crate::agent_install::mock_configuration_targets(|_| {
        crate::agent_install::InstallationInventoryState::Single
    });
    let home = Home::new();
    let state = home.state();
    state.db.save_mcp_server(&server(true)).unwrap();
    let spec = BatchSetupTargetSpec {
        target: BatchSetupTargetId::Claude,
        provider_id: "example".into(),
        provider_name: "example".into(),
        base_url: "https://gateway.example.test/anthropic".into(),
        model_id: "test-model".into(),
        extra_model_ids: Vec::new(),
        protocol: Some(crate::services::provider_api::ApiProtocol::Anthropic),
    };
    let first = issue_preview(
        &state,
        BatchProviderPreviewRequest {
            targets: vec![spec.clone()],
        },
    )
    .unwrap();
    let row = &first.preview.items[0];
    assert!(row.ready);
    assert_eq!(row.paths.len(), 2);
    state.db.save_mcp_server(&server(false)).unwrap();
    let out = apply_preview(
        &state,
        BatchProviderApplyRequest {
            targets: vec![spec],
            api_key: "synthetic-test-key".into(),
        },
        &first.preview_id,
    )
    .unwrap();
    assert_eq!(out.outcomes[0].status, BatchTargetStatus::Failed);
    assert!(!config::get_claude_mcp_path().exists());
    assert!(!config::get_claude_settings_path().exists());
}

#[test]
#[serial_test::serial]
fn claude_preview_first_and_existing_settings_mcp_matrix() {
    for existing in [false, true] {
        for enabled in [None, Some(true), Some(false)] {
            let home = Home::new();
            let state = home.state();
            if existing {
                config::write_json_file(
                    &config::get_claude_settings_path(),
                    &json!({"custom":"preserve", "env":{"UNRELATED":"keep"}}),
                )
                .unwrap();
            }
            let root = seed_root();
            config::write_json_file(&config::get_claude_mcp_path(), &root).unwrap();
            if let Some(enabled) = enabled {
                state.db.save_mcp_server(&server(enabled)).unwrap();
            }
            let before = fs::read(config::get_claude_mcp_path()).unwrap();
            let preview = ProviderService::preview_claude_quick_setup(&state, provider()).unwrap();
            let wire = serde_json::to_string(&preview).unwrap();
            assert!(!wire.contains("fixture-private-key"));
            assert!(!wire.contains("ANTHROPIC"));
            assert_eq!(
                preview.write_targets.len(),
                if enabled.is_none() { 1 } else { 2 }
            );
            assert_eq!(fs::read(config::get_claude_mcp_path()).unwrap(), before);
            assert!(state
                .db
                .get_provider_by_id(QUICK_SETUP_CLAUDE_PROVIDER_ID, "claude")
                .unwrap()
                .is_none());
            let outcome = apply(&state, preview);
            assert!(outcome.overall == ClaudeOverall::Applied);
            let settings: Value =
                config::read_json_file(&config::get_claude_settings_path()).unwrap();
            assert_eq!(
                settings["env"]["ANTHROPIC_AUTH_TOKEN"],
                "fixture-private-key"
            );
            if existing {
                assert_eq!(settings["custom"], "preserve");
                assert_eq!(settings["env"]["UNRELATED"], "keep");
            }
            let after: Value = config::read_json_file(&config::get_claude_mcp_path()).unwrap();
            assert_eq!(after["unknownRoot"], root["unknownRoot"]);
            assert_eq!(
                after["mcpServers"]["unmanaged"],
                root["mcpServers"]["unmanaged"]
            );
            match enabled {
                None => assert_eq!(fs::read(config::get_claude_mcp_path()).unwrap(), before),
                Some(false) => assert!(after["mcpServers"].get("managed").is_none()),
                Some(true) => {
                    assert!(after["mcpServers"]["managed"].get("name").is_none());
                    #[cfg(windows)]
                    assert_eq!(after["mcpServers"]["managed"]["command"], "cmd");
                }
            }
        }
    }
}

#[test]
#[serial]
fn claude_preview_missing_files_is_read_only_and_empty_mcp_stays_absent() {
    let home = Home::new();
    let state = home.state();
    let preview = ProviderService::preview_claude_quick_setup(&state, provider()).unwrap();
    assert!(!config::get_claude_config_dir().exists());
    assert!(!config::get_claude_mcp_path().exists());
    assert!(!config::rolling_backup_path(&config::get_claude_settings_path()).exists());
    assert_eq!(preview.write_targets.len(), 1);
    assert!(apply(&state, preview).overall == ClaudeOverall::Applied);
    assert!(!config::get_claude_mcp_path().exists());
}

#[test]
#[serial]
fn claude_preview_nonempty_disabled_creates_root_after_first_settings() {
    let home = Home::new();
    let state = home.state();
    state.db.save_mcp_server(&server(false)).unwrap();
    let preview = ProviderService::preview_claude_quick_setup(&state, provider()).unwrap();
    assert_eq!(preview.write_targets.len(), 2);
    assert!(apply(&state, preview).overall == ClaudeOverall::Applied);
    let root: Value = config::read_json_file(&config::get_claude_mcp_path()).unwrap();
    assert_eq!(root, json!({"mcpServers":{}}));
}

#[test]
#[serial]
fn claude_preview_changed_file_or_mcp_input_is_stale_and_single_claim() {
    for change_mcp in [false, true] {
        let home = Home::new();
        let state = home.state();
        let preview = ProviderService::preview_claude_quick_setup(&state, provider()).unwrap();
        let id = preview.preview_id.clone();
        if change_mcp {
            state.db.save_mcp_server(&server(true)).unwrap();
        } else {
            config::write_json_file(&config::get_claude_mcp_path(), &json!({"external":true}))
                .unwrap();
        }
        assert!(apply(&state, preview).overall == ClaudeOverall::Stale);
        assert!(!config::get_claude_settings_path().exists());
        assert!(state
            .db
            .get_provider_by_id(QUICK_SETUP_CLAUDE_PROVIDER_ID, "claude")
            .unwrap()
            .is_none());
        assert!(
            ProviderService::apply_claude_quick_setup_preview(
                &state,
                ClaudeQuickSetupApplyRequest { preview_id: id }
            )
            .overall
                == ClaudeOverall::Stale
        );
    }
}

#[test]
#[serial]
fn claude_preview_takeover_preserves_mcp_and_uses_native_builder() {
    let home = Home::new();
    let state = home.state();
    state.db.save_mcp_server(&server(true)).unwrap();
    config::write_json_file(&config::get_claude_mcp_path(), &seed_root()).unwrap();
    let before = fs::read(config::get_claude_mcp_path()).unwrap();
    futures::executor::block_on(state.db.save_live_backup("claude", "{\"env\":{}}")).unwrap();
    let preview = ProviderService::preview_claude_quick_setup(&state, provider()).unwrap();
    assert_eq!(preview.write_targets.len(), 1);
    assert!(apply(&state, preview).overall == ClaudeOverall::Applied);
    assert_eq!(fs::read(config::get_claude_mcp_path()).unwrap(), before);
    let settings: Value = config::read_json_file(&config::get_claude_settings_path()).unwrap();
    assert_ne!(
        settings["env"]["ANTHROPIC_AUTH_TOKEN"],
        "fixture-private-key"
    );
}

#[test]
#[serial]
fn claude_preview_failed_provider_insert_restores_owned_settings() {
    let home = Home::new();
    let state = home.state();
    state.db.conn.lock().unwrap().execute_batch("CREATE TRIGGER reject_claude BEFORE INSERT ON providers WHEN NEW.app_type='claude' BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    let preview = ProviderService::preview_claude_quick_setup(&state, provider()).unwrap();
    let outcome = apply(&state, preview);
    assert!(outcome.overall == ClaudeOverall::RolledBack);
    assert!(!config::get_claude_settings_path().exists());
    assert!(state
        .db
        .get_provider_by_id(QUICK_SETUP_CLAUDE_PROVIDER_ID, "claude")
        .unwrap()
        .is_none());
}

#[test]
#[serial]
fn claude_preview_capacity_expiry_and_duplicate_apply_are_bounded() {
    let home = Home::new();
    let state = home.state();
    let first = ProviderService::preview_claude_quick_setup(&state, provider()).unwrap();
    for _ in 0..CAPACITY {
        ProviderService::preview_claude_quick_setup(&state, provider()).unwrap();
    }
    assert!(apply(&state, first).overall == ClaudeOverall::Stale);
    let expired = ProviderService::preview_claude_quick_setup(&state, provider()).unwrap();
    store()
        .lock()
        .unwrap()
        .iter_mut()
        .find(|draft| draft.id == expired.preview_id)
        .unwrap()
        .created = Instant::now() - TTL;
    assert!(apply(&state, expired).overall == ClaudeOverall::Stale);
    let preview = ProviderService::preview_claude_quick_setup(&state, provider()).unwrap();
    let id = preview.preview_id.clone();
    assert!(apply(&state, preview).overall == ClaudeOverall::Applied);
    assert!(
        ProviderService::apply_claude_quick_setup_preview(
            &state,
            ClaudeQuickSetupApplyRequest { preview_id: id }
        )
        .overall
            == ClaudeOverall::Stale
    );
}
#[test]
#[serial]
fn claude_owned_compensation_restores_root_despite_external_settings() {
    let home = Home::new();
    let _state = home.state();
    let settings = config::get_claude_settings_path();
    let root = config::get_claude_mcp_path();
    config::write_json_file(&settings, &json!({"before":"settings"})).unwrap();
    config::write_json_file(&root, &json!({"before":"root"})).unwrap();
    let a = super::super::QuickSetupFileSnapshot::capture(settings.clone()).unwrap();
    let b = super::super::QuickSetupFileSnapshot::capture(root.clone()).unwrap();
    let _operation = config::file_mutation_scope();
    config::write_json_file(&settings, &json!({"owned":"settings"})).unwrap();
    config::write_json_file(&root, &json!({"owned":"root"})).unwrap();
    fs::write(&settings, b"{\"external\":true}").unwrap();
    assert!(a.restore_owned().is_err());
    b.restore_owned().unwrap();
    assert_eq!(fs::read(&settings).unwrap(), b"{\"external\":true}");
    assert!(b.matches_current().unwrap());
}

#[test]
#[serial]
fn claude_preview_failed_compensation_is_unknown() {
    let home = Home::new();
    let state = home.state();
    state.db.conn.lock().unwrap().execute_batch("CREATE TRIGGER tamper_claude AFTER INSERT ON providers WHEN NEW.app_type='claude' BEGIN UPDATE providers SET name='tampered' WHERE id=NEW.id AND app_type=NEW.app_type; END; CREATE TRIGGER deny_rollback BEFORE DELETE ON providers WHEN OLD.app_type='claude' BEGIN SELECT RAISE(ABORT,'fixture rollback blocked'); END;").unwrap();
    let preview = ProviderService::preview_claude_quick_setup(&state, provider()).unwrap();
    assert!(apply(&state, preview).overall == ClaudeOverall::Unknown);
    assert!(!config::get_claude_settings_path().exists());
    assert!(state
        .db
        .get_provider_by_id(QUICK_SETUP_CLAUDE_PROVIDER_ID, "claude")
        .unwrap()
        .is_some());
}
#[test]
#[serial]
fn claude_legacy_request_entry_rejects_without_business_writes() {
    let home = Home::new();
    let state = home.state();
    let settings = config::get_claude_settings_path();
    let root = config::get_claude_mcp_path();
    let before_settings = ProjectedFile::read(&settings).unwrap();
    let before_root = ProjectedFile::read(&root).unwrap();
    let local = crate::settings::get_current_provider(&AppType::Claude);
    assert!(
        ProviderService::apply_legacy_quick_setup(&state, AppType::Claude, provider()).is_err()
    );
    assert_eq!(ProjectedFile::read(&settings).unwrap(), before_settings);
    assert_eq!(ProjectedFile::read(&root).unwrap(), before_root);
    assert!(!config::get_claude_config_dir().exists());
    assert!(state
        .db
        .get_provider_by_id(QUICK_SETUP_CLAUDE_PROVIDER_ID, "claude")
        .unwrap()
        .is_none());
    assert!(state.db.get_current_provider("claude").unwrap().is_none());
    assert_eq!(
        crate::settings::get_current_provider(&AppType::Claude),
        local
    );
    assert!(
        futures::executor::block_on(state.db.get_live_backup("claude"))
            .unwrap()
            .is_none()
    );
    assert!(!config::rolling_backup_path(&settings).exists());
    assert!(!config::rolling_backup_path(&root).exists());
}
#[test]
#[serial]
fn claude_apply_root_writer_failure_reports_partial_retained_preimage() {
    let home = Home::new();
    let state = home.state();
    state.db.save_mcp_server(&server(true)).unwrap();
    let root = config::get_claude_mcp_path();
    config::write_json_file(&root, &seed_root()).unwrap();
    let before = fs::read(&root).unwrap();
    let preview = ProviderService::preview_claude_quick_setup(&state, provider()).unwrap();
    // Fault occurs after preview revalidation, during Provider persistence,
    // before the real root atomic writer. No synthetic outcome is returned.
    let marker = home.root.path().join(".claude.json.fyagent.undo.json");
    assert!(marker.starts_with(home.root.path()));
    state.db.conn.lock().unwrap().update_hook(Some(
        move |action: rusqlite::hooks::Action, _: &str, table: &str, _: i64| {
            if table == "providers" && action == rusqlite::hooks::Action::SQLITE_INSERT {
                fs::remove_file(&marker).unwrap();
                fs::create_dir(&marker).unwrap();
            }
        },
    ));
    let result = apply(&state, preview);
    state
        .db
        .conn
        .lock()
        .unwrap()
        .update_hook(None::<fn(rusqlite::hooks::Action, &str, &str, i64)>);
    assert!(result.overall == ClaudeOverall::Partial);
    assert!(result.provider_state == ClaudeProviderState::Applied);
    assert!(result.files[0].state == ClaudeFileState::Applied);
    assert!(result.files[1].state == ClaudeFileState::RolledBack);
    assert!(result.files[1].state != ClaudeFileState::NotAttempted);
    assert_eq!(fs::read(&root).unwrap(), before);
    assert!(state
        .db
        .get_provider_by_id(QUICK_SETUP_CLAUDE_PROVIDER_ID, "claude")
        .unwrap()
        .is_some());
    assert_eq!(
        state.db.get_current_provider("claude").unwrap().as_deref(),
        Some(QUICK_SETUP_CLAUDE_PROVIDER_ID)
    );
}
