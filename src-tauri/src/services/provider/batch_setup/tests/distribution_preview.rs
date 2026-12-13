use super::*;

fn with_installed(test: impl FnOnce(&AppState)) {
    let _installed = crate::agent_install::mock_configuration_targets(|_| {
        crate::agent_install::InstallationInventoryState::Single
    });
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    let _root = crate::config::TestHomeGuard::set(&root);
    let _omp =
        crate::omp_config::test_support::TestOmpEnv::with_input(home, None, None, None, None, None);
    let state = AppState::new(std::sync::Arc::new(
        crate::database::Database::memory().unwrap(),
    ));
    test(&state);
}

#[test]
#[serial_test::serial]
fn grok_chat_cannot_be_previewed_as_responses() {
    with_installed(|state| {
        let mut spec = review_spec();
        spec.target = BatchSetupTargetId::Grokbuild;
        let row = preview_single_target(state, &spec);
        assert!(!row.ready);
        assert!(row.paths.is_empty());
        assert!(row.warning.unwrap().contains("协议"));
    });
}

#[test]
#[serial_test::serial]
fn omp_anthropic_cannot_silently_default_to_chat() {
    with_installed(|state| {
        let mut spec = review_spec();
        spec.protocol = Some(ApiProtocol::Anthropic);
        let row = preview_single_target(state, &spec);
        assert!(!row.ready);
        assert!(row.paths.is_empty());
        assert!(row.warning.unwrap().contains("协议"));
    });
}

#[test]
#[serial_test::serial]
fn codex_requires_an_explicit_single_model_selection() {
    with_installed(|state| {
        let mut spec = review_spec();
        spec.target = BatchSetupTargetId::Codex;
        spec.extra_model_ids.push("other".into());
        let row = preview_single_target(state, &spec);
        assert!(!row.ready);
        assert!(row.paths.is_empty());
        assert!(row.warning.unwrap().contains("模型"));
        spec.extra_model_ids.clear();
        assert!(preview_single_target(state, &spec).ready);
        spec.protocol = None;
        assert!(preview_single_target(state, &spec).ready);
    });
}

#[test]
fn direct_protocol_matrix_and_legacy_defaults_match_the_writers() {
    use ApiProtocol::{Anthropic, Chat, Responses};
    use BatchSetupTargetId::{Claude, Codex, Grokbuild, Omp, Opencode, Workbuddy};
    for (target, default, supported) in [
        (Codex, Responses, &[Responses, Chat][..]),
        (Claude, Anthropic, &[Anthropic]),
        (Grokbuild, Responses, &[Responses]),
        (Omp, Chat, &[Chat, Responses]),
        (Opencode, Chat, &[Chat]),
        (Workbuddy, Chat, &[Chat]),
    ] {
        assert_eq!(distribution::default_protocol(target), Some(default));
        let mut spec = review_spec();
        spec.target = target;
        spec.protocol = None;
        assert!(selection_warning(&spec).is_none());
        for protocol in [Anthropic, Chat, Responses] {
            let plan = plan_distribution_target(target, protocol, &["example".into()], false);
            assert_eq!((plan.target, plan.protocol), (target, protocol));
            assert_eq!(plan.ready(), supported.contains(&protocol));
            spec.protocol = Some(protocol);
            assert_eq!(selection_warning(&spec).is_none(), plan.ready());
            if plan.ready() {
                assert!(plan.conversion.is_none());
            } else {
                assert_eq!(plan.blockers, [DistributionBlocker::UnsupportedProtocol]);
                let separate_endpoint = target == Claude || protocol == Anthropic;
                assert_eq!(plan.conversion, separate_endpoint.then_some(default));
            }
        }
    }
}

#[test]
fn custom_headers_never_fall_through_to_a_plain_writer() {
    use BatchSetupTargetId::{Claude, Codex, Grokbuild, Omp, Opencode, Workbuddy};
    for target in [Codex, Claude, Grokbuild, Omp, Opencode, Workbuddy] {
        let protocol = distribution::default_protocol(target).unwrap();
        let plan = plan_distribution_target(target, protocol, &["model".into()], true);
        assert!(!plan.ready());
        assert_eq!(plan.requires_header_plan, target == Codex);
        if target == Codex {
            assert!(plan.blockers.is_empty());
        } else {
            assert_eq!(plan.blockers, [DistributionBlocker::UnsupportedHeaders]);
        }
    }
    let blocked = plan_distribution_target(Grokbuild, ApiProtocol::Chat, &["model".into()], true);
    assert_eq!(
        blocked.blockers,
        [
            DistributionBlocker::UnsupportedProtocol,
            DistributionBlocker::UnsupportedHeaders
        ]
    );
}

#[test]
fn model_projection_discloses_exact_losses_and_honors_a_single_selection() {
    use BatchSetupTargetId::{Claude, Codex, Grokbuild, Omp, Opencode, Workbuddy};
    let models = [" Second ", "first", "Second", "second"].map(String::from);
    for target in [Codex, Claude, Grokbuild, Omp, Opencode, Workbuddy] {
        let protocol = distribution::default_protocol(target).unwrap();
        let plan = plan_distribution_target(target, protocol, &models, false);
        assert!(plan.blockers.is_empty());
        if matches!(target, Claude | Codex | Grokbuild) {
            assert_eq!(plan.model_ids, ["Second"]);
            assert_eq!(plan.dropped_model_ids, ["first", "second"]);
            assert!(!plan.ready());
        } else {
            assert_eq!(plan.model_ids, ["Second", "first", "second"]);
            assert!(plan.dropped_model_ids.is_empty());
            assert!(plan.ready());
        }
        let choice = plan_distribution_target(target, protocol, &models[1..2], false);
        assert!(choice.ready());
        assert_eq!(choice.model_ids, ["first"]);
    }
}

#[test]
fn invalid_primary_or_extra_model_is_not_silently_ignored() {
    for models in [
        Vec::new(),
        vec![" ".into(), "valid".into()],
        vec!["valid".into(), "bad\nid".into()],
        vec!["a//b".into()],
        vec!["a".repeat(161)],
    ] {
        let plan =
            plan_distribution_target(BatchSetupTargetId::Omp, ApiProtocol::Chat, &models, false);
        assert_eq!(plan.blockers, [DistributionBlocker::InvalidModels]);
        assert!(!plan.ready());
        assert!(plan.model_ids.is_empty());
    }
    let mut spec = review_spec();
    spec.extra_model_ids.push(" ".into());
    assert!(selection_warning(&spec).is_some());
}

#[test]
#[serial_test::serial]
fn incompatible_omp_gets_no_ticket_and_direct_apply_cannot_publish() {
    with_installed(|state| {
        let mut spec = review_spec();
        spec.protocol = Some(ApiProtocol::Anthropic);
        let preview = issue_preview(
            state,
            BatchProviderPreviewRequest {
                targets: vec![spec.clone()],
            },
        )
        .unwrap();
        assert!(!preview.preview.items[0].ready);
        let request = BatchProviderApplyRequest {
            api_key: "synthetic-test".into(),
            targets: vec![spec],
        };
        let rejected = apply_preview(state, request.clone(), &preview.preview_id).unwrap();
        assert_eq!(rejected.outcomes[0].receipt.reason, "preview_stale");
        let direct = apply_batch_provider_setup(state, request).unwrap();
        assert_eq!(direct.outcomes[0].receipt.reason, "invalid_request");
        assert_eq!(direct.outcomes[0].receipt.outcome, Outcome::NotWritten);
        let read = omp_config::read_omp_config().unwrap();
        assert_eq!(read.models_revision, "missing");
        assert_eq!(read.config_revision, "missing");
    });
}
