use super::super::{tests::with_test_home, ProviderService};
use super::*;
use crate::provider::Provider;
use crate::services::change_snapshot::undo;

fn provider(id: &str) -> Provider {
    Provider::with_id(
        id.into(),
        id.into(),
        json!({"env": {"ANTHROPIC_BASE_URL":"https://example.test"}}),
        None,
    )
}

#[test]
#[serial_test::serial]
fn snapshot_limits_children_to_target_and_preflights_later_dependencies() {
    with_test_home(|state, _home| {
        let another = provider("another");
        state.db.save_provider("claude", &another).unwrap();
        state
            .db
            .set_current_provider("claude", &another.id)
            .unwrap();
        let target = provider("inserted");
        #[cfg(target_os = "macos")]
        {
            let linked = crate::config::get_claude_mcp_path();
            std::os::unix::fs::symlink("unrelated-dotfile", linked).unwrap();
        }
        let receipt = ProviderService::tracked_mutation(
            state,
            AppType::Claude,
            Mutation::Add {
                provider: &target,
                live: false,
            },
            || {
                std::thread::scope(|threads| {
                    threads
                        .spawn(|| -> Result<(), AppError> {
                            state
                                .db
                                .set_config_snippet("claude", Some("external".into()))?;
                            state.db.save_live_backup_sync("claude", "external backup")
                        })
                        .join()
                        .unwrap()
                })?;
                state
                    .db
                    .add_custom_endpoint("claude", &another.id, "https://other.test")?;
                ProviderService::add_for_tracked_mutation(
                    state,
                    AppType::Claude,
                    target.clone(),
                    false,
                )
            },
        )
        .unwrap();
        let id = receipt.snapshot_id.unwrap();
        state
            .db
            .add_custom_endpoint("claude", &target.id, "https://later.test")
            .unwrap();
        let owner = ProviderDomain(state);
        let refused = undo(&id, false, None, &owner).unwrap();
        assert_eq!(refused.status, "conflict");
        assert_eq!(refused.conflict_paths, vec![db_path()]);
        assert!(state
            .db
            .get_provider_by_id(&target.id, "claude")
            .unwrap()
            .is_some());
        assert_eq!(
            undo(&id, true, Some(&refused.conflict_paths), &owner)
                .unwrap()
                .status,
            "undone"
        );
        assert!(state
            .db
            .get_provider_by_id(&target.id, "claude")
            .unwrap()
            .is_none());
        assert_eq!(
            state.db.get_config_snippet("claude").unwrap().as_deref(),
            Some("external")
        );
        assert_eq!(
            state
                .db
                .get_live_backup_sync("claude")
                .unwrap()
                .unwrap()
                .original_config,
            "external backup"
        );
        assert_eq!(
            super::super::endpoints::get_custom_endpoints(state, AppType::Claude, &another.id)
                .unwrap()
                .len(),
            1
        );
    });
}

#[test]
#[serial_test::serial]
fn workbuddy_snapshot_undo_never_accesses_proxy_rows_even_for_legacy_runtime() {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    with_test_home(|state, _home| {
        let codex = device(state, "codex", false, true, false).unwrap();
        let mut legacy = Payload {
            app: "workbuddy".into(),
            rows: RowChanges::between(Image::new(), Image::new()),
            before: codex.clone(),
            after: codex,
            pointer_changed: false,
            database_path: Some(
                crate::services::change_snapshot::business_database_identity(&state.db).unwrap(),
            ),
            headers: None,
        };
        legacy.before.runtime["app"]["enabled"] = json!(true);
        state
            .db
            .conn
            .lock()
            .unwrap()
            .authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
                AuthAction::Read {
                    table_name: "proxy_config",
                    ..
                }
                | AuthAction::Update {
                    table_name: "proxy_config",
                    ..
                }
                | AuthAction::Insert {
                    table_name: "proxy_config",
                }
                | AuthAction::Delete {
                    table_name: "proxy_config",
                } => Authorization::Deny,
                _ => Authorization::Allow,
            }));
        let binding = "workbuddy_subscription_binding_v1";
        let capture =
            Capture::start(state, "workbuddy", "model_save", true, None, &[], false).unwrap();
        state.db.set_setting(binding, "new").unwrap();
        let id = capture.finish(state).unwrap().unwrap();
        let owner = ProviderDomain(state);
        assert_eq!(undo(&id, false, None, &owner).unwrap().status, "undone");
        assert!(state.db.get_setting(binding).unwrap().is_none());
        let record = domain_document(&legacy);
        let current = owner.preflight(&record, &[]).unwrap();
        owner.restore(&record, &current).unwrap();
        owner.compensate(&record, &current).unwrap();
    });
}

#[test]
#[serial_test::serial]
fn snapshot_conflict_on_missing_runtime_row_is_read_only() {
    with_test_home(|state, _home| {
        let capture =
            Capture::start(state, "claude", "model_switch", true, None, &[], false).unwrap();
        let settings = DeviceStore::for_device().file("settings.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(&settings, br#"{"currentProviderClaude":"saved"}"#).unwrap();
        let mut config = state.db.read_global_proxy_config().unwrap().unwrap();
        config.enable_logging = !config.enable_logging;
        futures::executor::block_on(state.db.update_global_proxy_config(config)).unwrap();
        let id = capture.finish(state).unwrap().unwrap();
        state
            .db
            .conn
            .lock()
            .unwrap()
            .execute("DELETE FROM proxy_config WHERE app_type='claude'", [])
            .unwrap();
        let changes = || {
            state
                .db
                .conn
                .lock()
                .unwrap()
                .query_row("SELECT total_changes()", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        let before = changes();
        assert!(
            matches!(undo(&id, false, None, &ProviderDomain(state)), Err(AppError::Config(code)) if code == "snapshot_unrestorable")
        );
        assert_eq!(changes(), before);
        assert!(state.db.read_global_proxy_config().unwrap().is_none());
        std::fs::write(&settings, b"malformed").unwrap();
        let expected = [db_path(), crate::config::display_user_path(&settings)];
        assert!(
            matches!(undo(&id, true, Some(&expected), &ProviderDomain(state)), Err(AppError::Config(code)) if code == "snapshot_unrestorable")
        );
        assert_eq!(changes(), before);
        assert_eq!(std::fs::read(settings).unwrap(), b"malformed");
    });
}

#[test]
#[serial_test::serial]
fn snapshot_failed_device_read_publishes_undo_for_written_rows_and_files() {
    with_test_home(|state, _home| {
        let target = provider("inserted");
        let _scope = crate::config::file_mutation_scope();
        let capture = Capture::start(
            state,
            "claude",
            "model_save",
            false,
            None,
            &[&target.id],
            false,
        )
        .unwrap();
        state.db.save_provider("claude", &target).unwrap();
        let live = crate::config::get_claude_settings_path();
        crate::config::atomic_write(&live, b"written").unwrap();
        let settings = DeviceStore::for_device().file("settings.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(&settings, b"malformed").unwrap();
        let id = capture.finish(state).unwrap().unwrap();
        let entries = crate::services::change_snapshot::list(None).unwrap();
        assert!(entries
            .iter()
            .any(|entry| entry.snapshot_id == id && entry.can_undo));
        assert!(state
            .db
            .get_provider_by_id(&target.id, "claude")
            .unwrap()
            .is_some());
        assert_eq!(std::fs::read(&live).unwrap(), b"written");
        assert_eq!(std::fs::read(&settings).unwrap(), b"malformed");
        let owner = ProviderDomain(state);
        assert!(
            matches!(undo(&id, false, None, &owner), Err(AppError::Config(code)) if code == "snapshot_unrestorable")
        );
        std::fs::write(settings, b"{}").unwrap();
        state
            .db
            .add_custom_endpoint("claude", &target.id, "https://later.test")
            .unwrap();
        let refused = undo(&id, false, None, &owner).unwrap();
        assert_eq!(refused.conflict_paths, vec![db_path()]);
        assert_eq!(std::fs::read(&live).unwrap(), b"written");
        state
            .db
            .remove_custom_endpoint("claude", &target.id, "https://later.test")
            .unwrap();
        assert_eq!(undo(&id, false, None, &owner).unwrap().status, "undone");
        assert!(state
            .db
            .get_provider_by_id(&target.id, "claude")
            .unwrap()
            .is_none());
        assert!(!live.exists());
    });
}

#[test]
#[serial_test::serial]
fn snapshot_unreadable_row_postimage_recovers_scoped_baseline_with_confirmation() {
    with_test_home(|state, _home| {
        let target = provider("inserted");
        let another = provider("untouched");
        state.db.save_provider("claude", &another).unwrap();
        let capture = Capture::start(
            state,
            "claude",
            "model_save",
            false,
            None,
            &[&target.id],
            true,
        )
        .unwrap();
        state.db.save_provider("claude", &target).unwrap();
        state
            .db
            .add_custom_endpoint("claude", &another.id, "https://other.test")
            .unwrap();
        state
            .db
            .conn
            .lock()
            .unwrap()
            .execute(
                "ALTER TABLE provider_endpoints RENAME TO hidden_endpoints",
                [],
            )
            .unwrap();
        // The write may already have landed. Keep the original recovery ID
        // while reporting that readback failed, never a fabricated success.
        let id = capture.staged_id();
        assert!(matches!(
            capture.finish(state),
            Err(AppError::Config(code)) if code == "snapshot_observation_failed"
        ));
        state
            .db
            .conn
            .lock()
            .unwrap()
            .execute(
                "ALTER TABLE hidden_endpoints RENAME TO provider_endpoints",
                [],
            )
            .unwrap();
        let entries = crate::services::change_snapshot::list(None).unwrap();
        assert!(entries
            .iter()
            .any(|entry| entry.snapshot_id == id && entry.can_undo));
        let owner = ProviderDomain(state);
        let refused = undo(&id, false, None, &owner).unwrap();
        assert_eq!(refused.conflict_paths, vec![db_path()]);
        assert_eq!(
            undo(&id, true, Some(&refused.conflict_paths), &owner)
                .unwrap()
                .status,
            "undone"
        );
        assert!(state
            .db
            .get_provider_by_id(&target.id, "claude")
            .unwrap()
            .is_none());
        assert_eq!(
            super::super::endpoints::get_custom_endpoints(state, AppType::Claude, &another.id)
                .unwrap()
                .len(),
            1
        );
    });
}

#[test]
#[serial_test::serial]
fn snapshot_pointer_cas_refusal_preserves_external_pointer_and_reverts_rows() {
    with_test_home(|state, _home| {
        let target = provider("inserted");
        let path = DeviceStore::for_device().file("settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, br#"{"currentProviderClaude":"old"}"#).unwrap();
        let capture = Capture::start(
            state,
            "claude",
            "model_save",
            false,
            None,
            &[&target.id],
            false,
        )
        .unwrap();
        state.db.save_provider("claude", &target).unwrap();
        std::fs::write(&path, br#"{"currentProviderClaude":"inserted"}"#).unwrap();
        let id = capture.finish(state).unwrap().unwrap();
        let changed = std::sync::atomic::AtomicBool::new(false);
        state
            .db
            .set_change_listener(move |table| {
                if table == "providers" && !changed.swap(true, std::sync::atomic::Ordering::SeqCst)
                {
                    std::fs::write(&path, br#"{"currentProviderClaude":"external"}"#).unwrap();
                }
            })
            .unwrap();
        assert!(undo(&id, false, None, &ProviderDomain(state)).is_err());
        assert_eq!(
            crate::settings::snapshot_current_provider(&AppType::Claude)
                .unwrap()
                .as_deref(),
            Some("external")
        );
        assert!(state
            .db
            .get_provider_by_id(&target.id, "claude")
            .unwrap()
            .is_some());
    });
}

#[test]
#[serial_test::serial]
fn snapshot_refuses_undo_against_identical_database_at_different_path() {
    struct EnvRestore {
        old_test_home: Option<std::ffi::OsString>,
        old_home: Option<std::ffi::OsString>,
    }
    impl EnvRestore {
        fn capture() -> Self {
            Self {
                old_test_home: std::env::var_os("FYAGENT_TEST_HOME"),
                old_home: std::env::var_os("HOME"),
            }
        }
        fn set(path: &std::path::Path) {
            std::env::set_var("FYAGENT_TEST_HOME", path);
            std::env::set_var("HOME", path);
        }
    }
    impl Drop for EnvRestore {
        fn drop(&mut self) {
            match self.old_test_home.take() {
                Some(v) => std::env::set_var("FYAGENT_TEST_HOME", v),
                None => std::env::remove_var("FYAGENT_TEST_HOME"),
            }
            match self.old_home.take() {
                Some(v) => std::env::set_var("HOME", v),
                None => std::env::remove_var("HOME"),
            }
        }
    }

    let _restore = EnvRestore::capture();
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let another = provider("another");
    let target = provider("inserted-cross-db");

    // Record a snapshot against database A.
    EnvRestore::set(dir_a.path());
    let db_a = std::sync::Arc::new(crate::database::Database::init().unwrap());
    let state_a = AppState::new(db_a);
    state_a.db.save_provider("claude", &another).unwrap();
    state_a
        .db
        .set_current_provider("claude", &another.id)
        .unwrap();
    let receipt = ProviderService::tracked_mutation(
        &state_a,
        AppType::Claude,
        Mutation::Add {
            provider: &target,
            live: false,
        },
        || {
            ProviderService::add_for_tracked_mutation(
                &state_a,
                AppType::Claude,
                target.clone(),
                false,
            )
        },
    )
    .unwrap();
    let snapshot_id = receipt.snapshot_id.unwrap();
    drop(state_a);

    // Clone database A verbatim to a different path (database B).
    let file_a = dir_a.path().join(".fyagent").join("fyagent.db");
    let file_b = dir_b.path().join(".fyagent").join("fyagent.db");
    std::fs::create_dir_all(file_b.parent().unwrap()).unwrap();
    std::fs::copy(&file_a, &file_b).unwrap();

    // Switching config dir to B must refuse undo even with force=true, leaving B untouched.
    EnvRestore::set(dir_b.path());
    let db_b = std::sync::Arc::new(crate::database::Database::init().unwrap());
    let state_b = AppState::new(db_b);
    let owner_b = ProviderDomain(&state_b);
    assert!(matches!(
        undo(&snapshot_id, false, None, &owner_b),
        Err(AppError::Conflict(_))
    ));
    let confirmed_b = vec![db_path()];
    assert!(matches!(
        undo(&snapshot_id, true, Some(&confirmed_b), &owner_b),
        Err(AppError::Conflict(_))
    ));
    assert!(state_b
        .db
        .get_provider_by_id(&target.id, "claude")
        .unwrap()
        .is_some());

    // Switching back to database A allows undo cleanly while B remains untouched.
    EnvRestore::set(dir_a.path());
    let db_a = std::sync::Arc::new(crate::database::Database::init().unwrap());
    let state_a = AppState::new(db_a);
    assert_eq!(
        undo(&snapshot_id, false, None, &ProviderDomain(&state_a))
            .unwrap()
            .status,
        "undone"
    );
    assert!(state_a
        .db
        .get_provider_by_id(&target.id, "claude")
        .unwrap()
        .is_none());
    assert!(state_b
        .db
        .get_provider_by_id(&target.id, "claude")
        .unwrap()
        .is_some());
}

#[test]
#[serial_test::serial]
fn snapshot_undo_compensates_global_proxy_config_when_listener_port_is_occupied() {
    with_test_home(|state, _home| {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _enter = rt.enter();

        // Start proxy on an OS-allocated loopback port so the snapshot captures was_running=true.
        let mut initial_global = state.db.read_global_proxy_config().unwrap().unwrap();
        initial_global.listen_address = "127.0.0.1".into();
        initial_global.listen_port = 0;
        initial_global.proxy_enabled = true;
        futures::executor::block_on(state.db.update_global_proxy_config(initial_global)).unwrap();
        let info = futures::executor::block_on(state.proxy_service.start()).unwrap();
        let occupied_port = info.port;
        assert!(futures::executor::block_on(
            state.proxy_service.is_running()
        ));

        let target = provider("runtime-port-conflict");
        let capture = Capture::start(
            state,
            "claude",
            "model_switch",
            true,
            None,
            &[&target.id],
            false,
        )
        .unwrap();

        // Simulate mutation stopping listener and updating proxy config + provider row.
        state.db.save_provider("claude", &target).unwrap();
        futures::executor::block_on(state.proxy_service.stop()).unwrap();
        let mut after_global = state.db.read_global_proxy_config().unwrap().unwrap();
        after_global.proxy_enabled = false;
        after_global.listen_port = 15721;
        after_global.enable_logging = !after_global.enable_logging;
        futures::executor::block_on(state.db.update_global_proxy_config(after_global.clone()))
            .unwrap();
        let snapshot_id = capture.finish(state).unwrap().unwrap();

        // Occupy the listener port before undo so restarting the proxy fails on bind.
        let blocker = std::net::TcpListener::bind(("127.0.0.1", occupied_port)).unwrap();
        let err = undo(&snapshot_id, false, None, &ProviderDomain(state)).unwrap_err();
        assert!(
            !matches!(&err, AppError::Config(code) if code == "snapshot_compensation_incomplete"),
            "runtime rollback should compensate cleanly, got {err:?}"
        );
        assert!(!futures::executor::block_on(
            state.proxy_service.is_running()
        ));
        assert_eq!(
            serde_json::to_value(state.db.read_global_proxy_config().unwrap().unwrap()).unwrap(),
            serde_json::to_value(&after_global).unwrap(),
            "global proxy config written before failed bind must be compensated immediately"
        );
        assert!(state
            .db
            .get_provider_by_id(&target.id, "claude")
            .unwrap()
            .is_some());
        assert!(crate::services::change_snapshot::list(None)
            .unwrap()
            .into_iter()
            .any(|entry| entry.snapshot_id == snapshot_id && entry.can_undo));

        // Once the port is freed, the same snapshot undoes cleanly.
        drop(blocker);
        assert_eq!(
            undo(&snapshot_id, false, None, &ProviderDomain(state))
                .unwrap()
                .status,
            "undone"
        );
        assert!(futures::executor::block_on(
            state.proxy_service.is_running()
        ));
        assert_eq!(
            state
                .db
                .read_global_proxy_config()
                .unwrap()
                .unwrap()
                .listen_port,
            occupied_port
        );
        assert!(state
            .db
            .get_provider_by_id(&target.id, "claude")
            .unwrap()
            .is_none());
        let _ = futures::executor::block_on(state.proxy_service.stop());
    });
}

#[test]
#[serial_test::serial]
fn snapshot_abort_preserves_staged_recovery_when_domain_revert_fails() {
    with_test_home(|state, _home| {
        let target = provider("abort-preserved");
        let capture = Capture::start(
            state,
            "claude",
            "model_save",
            false,
            None,
            &[&target.id],
            true,
        )
        .unwrap();
        let staged_id = capture.draft.staged_id();
        state.db.save_provider("claude", &target).unwrap();
        state
            .db
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER reject_provider_delete BEFORE DELETE ON providers
                 BEGIN SELECT RAISE(ABORT, 'blocked revert'); END;",
            )
            .unwrap();

        assert!(capture.abort(state).is_err());

        // Staged recovery must survive because revert_domain failed before draft drop.
        let entries = crate::services::change_snapshot::list(None).unwrap();
        assert!(entries
            .iter()
            .any(|entry| entry.snapshot_id == staged_id && entry.can_undo));

        state
            .db
            .conn
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER reject_provider_delete;")
            .unwrap();
        let owner = ProviderDomain(state);
        let refused = undo(&staged_id, false, None, &owner).unwrap();
        assert_eq!(refused.status, "conflict");
        assert_eq!(
            undo(&staged_id, true, Some(&refused.conflict_paths), &owner)
                .unwrap()
                .status,
            "undone"
        );
        assert!(state
            .db
            .get_provider_by_id(&target.id, "claude")
            .unwrap()
            .is_none());
    });
}
