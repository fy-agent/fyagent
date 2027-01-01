#![cfg(test)]
use super::*;

#[tokio::test]
async fn selected_installation_loss_before_close_returns_incomplete_without_force_or_launch() {
    let installed = restart_application("primary");
    let original_instance = restart_instance(4242);
    let harness = restart_harness(installed.clone());
    harness.platform.queue_runtime([
        RuntimeInspection::Running(vec![original_instance.clone()]),
        RuntimeInspection::Running(vec![original_instance]),
    ]);

    let first = harness.service.request_restart().await;
    let CodexDesktopRestartOutcome::ConfirmationRequired { token, .. } = first else {
        panic!("a trusted running fixture must enter confirmation");
    };

    // Execution may rebuild its plan, but a second exact candidate read
    // must still validate the selected app before any close call.
    harness.platform.queue_candidates([
        RestartCandidateInspection::Trusted(vec![restart_candidate(installed)]),
        RestartCandidateInspection::NotInstalled,
    ]);
    let second = harness.service.continue_restart_with_force(&token).await;
    assert!(matches!(
        second,
        CodexDesktopRestartOutcome::Incomplete { .. }
    ));
    assert_eq!(harness.platform.force_calls.load(Ordering::SeqCst), 0);
    assert_eq!(harness.platform.launch_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn force_failure_returns_incomplete_and_never_launches() {
    let original_instance = restart_instance(4242);
    let harness = restart_harness(restart_application("primary"));
    harness.platform.queue_runtime([
        RuntimeInspection::Running(vec![original_instance.clone()]),
        RuntimeInspection::Running(vec![original_instance]),
    ]);
    harness.platform.queue_force_results([false]);

    let first = harness.service.request_restart().await;
    let CodexDesktopRestartOutcome::ConfirmationRequired { token, .. } = first else {
        panic!("first request must create a confirmation capability");
    };
    let outcome = harness.service.continue_restart_with_force(&token).await;

    assert!(matches!(
        outcome,
        CodexDesktopRestartOutcome::Incomplete { .. }
    ));
    assert_eq!(harness.platform.force_calls.load(Ordering::SeqCst), 1);
    assert_eq!(harness.platform.launch_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn launch_verification_waits_for_a_trusted_runtime_to_become_ready() {
    let original_instance = restart_instance(4242);
    let harness = restart_harness_with_timing(
        restart_application("primary"),
        RestartTiming {
            close_timeout: Duration::ZERO,
            launch_verify_timeout: Duration::from_secs(1),
            poll_interval: Duration::ZERO,
            capability_ttl: Duration::from_secs(60),
        },
    );
    harness.platform.queue_runtime([
        RuntimeInspection::Running(vec![original_instance.clone()]),
        RuntimeInspection::Running(vec![original_instance]),
        // The exact runtime is not immediately visible after launch. The
        // service must keep waiting without exposing phase details.
        RuntimeInspection::NotRunning,
        RuntimeInspection::Running(vec![restart_instance(9000)]),
    ]);
    harness.platform.queue_liveness([false]);

    let first = harness.service.request_restart().await;
    let CodexDesktopRestartOutcome::ConfirmationRequired { token, .. } = first else {
        panic!("the running fixture must produce a confirmation capability");
    };
    let outcome = harness.service.continue_restart_with_force(&token).await;

    assert_eq!(outcome, CodexDesktopRestartOutcome::Restarted);
    assert_eq!(harness.platform.launch_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn launch_verification_failure_is_incomplete_without_technical_error_details() {
    let original_instance = restart_instance(4242);
    let harness = restart_harness(restart_application("primary"));
    harness.platform.queue_runtime([
        RuntimeInspection::Running(vec![original_instance.clone()]),
        RuntimeInspection::Running(vec![original_instance]),
        RuntimeInspection::NotRunning,
    ]);
    harness.platform.queue_liveness([false]);

    let first = harness.service.request_restart().await;
    let CodexDesktopRestartOutcome::ConfirmationRequired { token, .. } = first else {
        panic!("the running fixture must produce a confirmation capability");
    };
    let outcome = harness.service.continue_restart_with_force(&token).await;

    assert!(matches!(
        outcome,
        CodexDesktopRestartOutcome::Incomplete { .. }
    ));
    assert_eq!(harness.platform.launch_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn declining_restart_discards_the_capability_and_allows_a_new_confirmation() {
    let original_instance = restart_instance(4242);
    let harness = restart_harness(restart_application("primary"));
    harness.platform.queue_runtime([
        RuntimeInspection::Running(vec![original_instance.clone()]),
        RuntimeInspection::Running(vec![original_instance]),
    ]);

    let first = harness.service.request_restart().await;
    let CodexDesktopRestartOutcome::ConfirmationRequired { token, .. } = first else {
        panic!("the first request must issue an opaque confirmation capability");
    };

    harness.service.cancel_restart_with_force(&token);
    let retry = harness.service.request_restart().await;

    assert!(matches!(
        retry,
        CodexDesktopRestartOutcome::ConfirmationRequired { .. }
    ));
    assert_eq!(harness.platform.force_calls.load(Ordering::SeqCst), 0);
    assert_eq!(harness.platform.launch_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn expired_or_reused_capabilities_fail_closed_without_process_actions() {
    let original_instance = restart_instance(4242);
    let harness = restart_harness_with_timing(
        restart_application("primary"),
        RestartTiming {
            capability_ttl: Duration::from_millis(1),
            ..immediate_restart_timing()
        },
    );
    harness
        .platform
        .queue_runtime([RuntimeInspection::Running(vec![original_instance])]);

    let first = harness.service.request_restart().await;
    let CodexDesktopRestartOutcome::ConfirmationRequired { token, .. } = first else {
        panic!("the running fixture must issue a capability");
    };
    harness.capability_clock.advance_millis(2);

    assert_eq!(
        harness.service.continue_restart_with_force(&token).await,
        manual_untrusted_restart()
    );
    assert_eq!(harness.platform.force_calls.load(Ordering::SeqCst), 0);
    assert_eq!(harness.platform.launch_calls.load(Ordering::SeqCst), 0);

    // A consumed/unknown opaque token produces the same fail-closed DTO;
    // callers cannot use it to infer local runtime state.
    assert_eq!(
        harness
            .service
            .continue_restart_with_force("tampered-token")
            .await,
        manual_untrusted_restart()
    );
}

#[tokio::test]
async fn untrusted_target_never_reaches_runtime_force_or_launch_boundaries() {
    let harness = restart_harness(restart_application("primary"));
    harness
        .platform
        .queue_candidates([RestartCandidateInspection::UntrustedTarget]);

    assert_eq!(
        harness.service.request_restart().await,
        CodexDesktopRestartOutcome::ManualRestartRequired {
            reason: CodexDesktopManualRestartReason::UntrustedTarget,
        }
    );
    assert_eq!(harness.platform.force_calls.load(Ordering::SeqCst), 0);
    assert_eq!(harness.platform.launch_calls.load(Ordering::SeqCst), 0);
    assert!(recover_lock(&harness.platform.force_targets).is_empty());
    assert!(recover_lock(&harness.platform.launch_targets).is_empty());
}

#[tokio::test]
async fn multiple_trusted_installations_are_ambiguous_but_never_destructive() {
    let harness = restart_harness(restart_application("primary"));
    harness.platform.queue_candidates([
        RestartCandidateInspection::AmbiguousInstallations,
        RestartCandidateInspection::AmbiguousInstallations,
    ]);

    assert_eq!(
        harness.service.get_runtime_status().await.unwrap(),
        CodexDesktopRuntimeStatus::Ambiguous {
            reason: CodexDesktopRuntimeAmbiguity::Installations,
        }
    );
    assert_eq!(
        harness.service.request_restart().await,
        CodexDesktopRestartOutcome::ManualRestartRequired {
            reason: CodexDesktopManualRestartReason::UntrustedTarget,
        }
    );
    assert_eq!(harness.platform.force_calls.load(Ordering::SeqCst), 0);
    assert_eq!(harness.platform.launch_calls.load(Ordering::SeqCst), 0);
    assert!(recover_lock(&harness.platform.force_targets).is_empty());
    assert!(recover_lock(&harness.platform.launch_targets).is_empty());
}
