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
        let refused = undo(&id, false, None, &ProviderDomain(state)).unwrap();
        assert_eq!(changes(), before);
        assert_eq!(refused.status, "conflict");
        assert_eq!(refused.conflict_paths, vec![db_path()]);
        assert!(state.db.read_global_proxy_config().unwrap().is_none());
        std::fs::write(&settings, b"malformed").unwrap();
        let mut expected = vec![db_path(), crate::config::display_user_path(&settings)];
        expected.sort();
        let refused = undo(&id, false, None, &ProviderDomain(state)).unwrap();
        assert_eq!(refused.conflict_paths, expected);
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
        assert_eq!(undo(&id, false, None, &owner).unwrap().status, "conflict");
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
        let id = capture.finish(state).unwrap().unwrap();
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
