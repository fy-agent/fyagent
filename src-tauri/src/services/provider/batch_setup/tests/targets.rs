use super::*;
use crate::{
    agent_install::{mock_configuration_targets, InstallationInventoryState as Inventory},
    services::external_agents::AgentCatalogId,
};
use serial_test::serial;

fn with_omp(test: impl FnOnce(&AppState, &std::path::Path)) {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    let _home = crate::config::TestHomeGuard::set(&root);
    let _env = omp_config::test_support::TestOmpEnv::with_input(home, None, None, None, None, None);
    let state = AppState::new(std::sync::Arc::new(
        crate::database::Database::memory().unwrap(),
    ));
    test(&state, &root.join(".omp"));
}

fn preview_request() -> BatchProviderPreviewRequest {
    BatchProviderPreviewRequest {
        targets: vec![review_spec()],
    }
}

fn apply_request() -> BatchProviderApplyRequest {
    BatchProviderApplyRequest {
        api_key: "synthetic-test".into(),
        targets: vec![review_spec()],
    }
}

#[test]
#[serial]
fn absent_omp_gets_no_ticket_and_cannot_create_a_directory() {
    with_omp(|state, root| {
        let _guard = mock_configuration_targets(|agent| {
            assert_eq!(agent, AgentCatalogId::Omp);
            Inventory::NotObserved
        });
        let preview = issue_preview(state, preview_request()).unwrap();
        let _installed = mock_configuration_targets(|_| Inventory::Single);
        let result = apply_preview(state, apply_request(), &preview.preview_id).unwrap();
        assert!(!root.exists());
        assert!(!preview.preview.items[0].ready);
        assert!(preview.preview.items[0].warning.is_some());
        assert!(preview.preview.items[0].paths.is_empty());
        assert_eq!(result.outcomes[0].receipt.outcome, Outcome::NotWritten);
    });
}

#[test]
#[serial]
fn leftover_omp_files_do_not_prove_installation_even_for_direct_apply() {
    with_omp(|state, root| {
        let models = root.join("agent/models.yml");
        std::fs::create_dir_all(models.parent().unwrap()).unwrap();
        std::fs::write(&models, "providers: {}\n").unwrap();
        for inventory in [
            Inventory::NotObserved,
            Inventory::Unknown,
            Inventory::Multiple,
            Inventory::Unsupported,
        ] {
            let _guard = mock_configuration_targets(move |_| inventory);
            let preview = preview_batch_provider_setup(state, preview_request()).unwrap();
            let result = apply_batch_provider_setup(state, apply_request()).unwrap();
            assert!(!preview.items[0].ready);
            assert_eq!(result.outcomes[0].receipt.outcome, Outcome::NotWritten);
            assert_eq!(std::fs::read(&models).unwrap(), b"providers: {}\n");
            assert_eq!(std::fs::read_dir(root.join("agent")).unwrap().count(), 1);
        }
    });
}

#[test]
#[serial]
fn uninstall_after_preview_consumes_ticket_without_writing() {
    with_omp(|state, root| {
        let _guard = mock_configuration_targets(|_| Inventory::Single);
        let preview = issue_preview(state, preview_request()).unwrap();
        assert!(preview.preview.items[0].ready);
        {
            let _missing = mock_configuration_targets(|_| Inventory::NotObserved);
            let result = apply_preview(state, apply_request(), &preview.preview_id).unwrap();
            assert_eq!(result.outcomes[0].receipt.outcome, Outcome::NotWritten);
            assert_eq!(result.outcomes[0].receipt.reason, "preview_stale");
        }
        let retry = apply_preview(state, apply_request(), &preview.preview_id).unwrap();
        assert_eq!(retry.outcomes[0].receipt.reason, "preview_stale");
        assert!(!root.exists());
    });
}

#[test]
#[serial]
fn disappearance_between_ticket_claim_and_write_stops_omp() {
    with_omp(|state, root| {
        let _guard = mock_configuration_targets(|_| Inventory::Single);
        let preview = issue_preview(state, preview_request()).unwrap();
        assert!(preview.preview.items[0].ready);
        let first = std::cell::Cell::new(true);
        let _changed = mock_configuration_targets(move |_| {
            if first.replace(false) {
                Inventory::Single
            } else {
                Inventory::Unknown
            }
        });
        let result = apply_preview(state, apply_request(), &preview.preview_id).unwrap();
        assert_eq!(result.outcomes[0].receipt.outcome, Outcome::NotWritten);
        assert!(!root.exists());
    });
}

#[test]
#[serial]
fn changing_installation_while_issuing_preview_rejects_the_ticket() {
    with_omp(|state, root| {
        let first = std::cell::Cell::new(true);
        let _removed = mock_configuration_targets(move |_| {
            if first.replace(false) {
                Inventory::Single
            } else {
                Inventory::Unknown
            }
        });
        let preview = issue_preview(state, preview_request()).unwrap();
        assert!(!preview.preview.items[0].ready);
        let _restored = mock_configuration_targets(|_| Inventory::Single);
        let result = apply_preview(state, apply_request(), &preview.preview_id).unwrap();
        assert_eq!(result.outcomes[0].receipt.outcome, Outcome::NotWritten);
        assert!(!root.exists());
    });
}

#[test]
#[serial]
fn preview_requires_evidence_for_the_correct_product() {
    with_omp(|state, _| {
        for (target, expected) in [
            (BatchSetupTargetId::Omp, AgentCatalogId::Omp),
            (BatchSetupTargetId::Grokbuild, AgentCatalogId::GrokBuild),
            (BatchSetupTargetId::Claude, AgentCatalogId::ClaudeCode),
            (BatchSetupTargetId::Codex, AgentCatalogId::Codex),
            (BatchSetupTargetId::Workbuddy, AgentCatalogId::WorkBuddy),
            (BatchSetupTargetId::Opencode, AgentCatalogId::OpenCode),
        ] {
            let _guard = mock_configuration_targets(move |agent| {
                assert_eq!(agent, expected);
                Inventory::Unknown
            });
            let mut request = preview_request();
            request.targets[0].target = target;
            let item = preview_batch_provider_setup(state, request)
                .unwrap()
                .items
                .remove(0);
            assert_eq!(item.target, target);
            assert!(!item.ready);
            assert!(item.paths.is_empty());
            assert!(item.warning.is_some());
        }
    });
}
