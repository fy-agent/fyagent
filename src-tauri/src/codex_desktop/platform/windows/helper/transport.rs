//! Windows helper observation and single-lifetime gate semantics.
use crate::codex_desktop::error::{InstallerError, InstallerErrorCode};
use fyagent_user_helper::UserHelperAction;
use std::{
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub(super) enum PipePhase {
    Handshake,
    Operation,
}

impl PipePhase {
    pub(super) fn interrupted(&self) -> InstallerError {
        let (code, message) = match self {
            Self::Handshake => (
                "helper_handshake_interrupted",
                "the user-helper connection was interrupted before admission",
            ),
            Self::Operation => (
                "helper_pipe_interrupted",
                "the user-helper connection was interrupted before the operation settled",
            ),
        };
        InstallerError::new(InstallerErrorCode::WindowsDeploymentFailed)
            .with_platform_error_code(code)
            .with_diagnostic_message(message)
    }
}

pub(super) enum PipeRead<T> {
    Message(T),
    Closed,
}

impl<T> PipeRead<T> {
    pub(super) fn required(self, phase: PipePhase) -> Result<T, InstallerError> {
        match self {
            Self::Message(message) => Ok(message),
            Self::Closed => Err(phase.interrupted()),
        }
    }
}

/// Exit proves that an unpinned CLI worker is gone, not that its changes
/// succeeded. Package deployment can outlive its worker and needs terminal proof.
pub(super) fn can_release_failed_helper(
    action: UserHelperAction,
    has_package_resources: bool,
    process_reaped: bool,
) -> bool {
    !action.requires_package_bridge() && !has_package_resources && process_reaped
}

const HELPER_BUSY_PLATFORM_CODE: &str = "helper_busy";

pub(super) enum HelperGateState<R> {
    Idle,
    Active,
    Quarantined { _lifetime: Box<R> },
}

/// Enters the single helper gate. An active lifetime is waited for up to
/// `wait`; a quarantined lifetime still fails at once because it has no
/// terminal proof and must never be released by a later request.
pub(super) fn enter_helper_gate<R>(
    gate: &Mutex<HelperGateState<R>>,
    released: &Condvar,
    wait: Duration,
) -> Result<(), InstallerError> {
    let deadline = Instant::now() + wait;
    let mut state = gate.lock().map_err(|_| helper_quarantine_error())?;
    loop {
        match &*state {
            HelperGateState::Idle => {
                *state = HelperGateState::Active;
                return Ok(());
            }
            HelperGateState::Quarantined { .. } => return Err(helper_quarantine_error()),
            HelperGateState::Active => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(helper_busy_error());
                }
                state = released
                    .wait_timeout(state, remaining)
                    .map_err(|_| helper_quarantine_error())?
                    .0;
            }
        }
    }
}

pub(super) fn leave_helper_gate<R>(gate: &Mutex<HelperGateState<R>>, released: &Condvar) {
    if let Ok(mut state) = gate.lock() {
        if matches!(*state, HelperGateState::Active) {
            *state = HelperGateState::Idle;
        }
    }
    released.notify_all();
}

pub(super) fn quarantine_helper_gate<R>(
    gate: &Mutex<HelperGateState<R>>,
    released: &Condvar,
    lifetime: R,
) {
    match gate.lock() {
        Ok(mut state) if matches!(*state, HelperGateState::Active) => {
            *state = HelperGateState::Quarantined {
                _lifetime: Box::new(lifetime),
            };
        }
        _ => {
            // A poisoned or inconsistent gate must fail closed. Leaking is
            // intentional: releasing this pin without terminal proof would
            // reopen the package-replacement race.
            Box::leak(Box::new(lifetime));
        }
    }
    // Waiters must observe the quarantine now instead of timing out later.
    released.notify_all();
}

fn helper_busy_error() -> InstallerError {
    InstallerError::new(InstallerErrorCode::WindowsDeploymentFailed)
        .with_platform_error_code(HELPER_BUSY_PLATFORM_CODE)
        .with_diagnostic_message(
            "another current-user helper operation did not finish within the bounded wait",
        )
}

fn helper_quarantine_error() -> InstallerError {
    InstallerError::new(InstallerErrorCode::WindowsDeploymentFailed)
        .with_platform_error_code("helper_quarantined")
        .with_diagnostic_message(
            "a prior current-user helper lifetime remains retained without terminal proof",
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use fyagent_user_helper::GrokToolAction;

    fn platform_code(error: &InstallerError) -> Option<String> {
        error.to_dto().details.platform_error_code
    }

    #[test]
    fn disconnect_cannot_supply_a_handshake_or_a_terminal_message() {
        for (phase, code) in [
            (PipePhase::Handshake, "helper_handshake_interrupted"),
            (PipePhase::Operation, "helper_pipe_interrupted"),
        ] {
            let err = PipeRead::<()>::Closed.required(phase).unwrap_err();
            assert_eq!(platform_code(&err).as_deref(), Some(code));
        }
        assert_eq!(
            PipeRead::Message(7).required(PipePhase::Operation).unwrap(),
            7
        );
    }

    #[test]
    fn helper_gate_waits_for_an_active_lifetime_to_finish() {
        let gate = Mutex::new(HelperGateState::<()>::Idle);
        let released = Condvar::new();
        enter_helper_gate(&gate, &released, Duration::ZERO).unwrap();
        std::thread::scope(|scope| {
            let waiter =
                scope.spawn(|| enter_helper_gate(&gate, &released, Duration::from_secs(10)));
            std::thread::sleep(Duration::from_millis(100));
            leave_helper_gate(&gate, &released);
            waiter
                .join()
                .unwrap()
                .expect("the queued request must enter after finish");
        });
        assert!(matches!(*gate.lock().unwrap(), HelperGateState::Active));
        leave_helper_gate(&gate, &released);
        assert!(matches!(*gate.lock().unwrap(), HelperGateState::Idle));
    }

    #[test]
    fn helper_gate_wait_is_bounded_and_reports_busy() {
        let gate = Mutex::new(HelperGateState::<()>::Idle);
        let released = Condvar::new();
        enter_helper_gate(&gate, &released, Duration::ZERO).unwrap();
        let started = Instant::now();
        let error = enter_helper_gate(&gate, &released, Duration::from_millis(50)).unwrap_err();
        assert!(started.elapsed() >= Duration::from_millis(50));
        assert_eq!(
            platform_code(&error).as_deref(),
            Some(HELPER_BUSY_PLATFORM_CODE)
        );
        assert!(matches!(*gate.lock().unwrap(), HelperGateState::Active));
    }

    #[test]
    fn quarantine_retains_the_active_lifetime_and_rejects_subsequent_requests() {
        let gate = Mutex::new(HelperGateState::Idle);
        let released = Condvar::new();
        enter_helper_gate(&gate, &released, Duration::ZERO).unwrap();
        let lifetime = std::sync::Arc::new(());
        let retained = std::sync::Arc::downgrade(&lifetime);
        quarantine_helper_gate(&gate, &released, lifetime);
        let started = Instant::now();
        let error = enter_helper_gate(&gate, &released, Duration::from_secs(10)).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(platform_code(&error).as_deref(), Some("helper_quarantined"));
        assert_eq!(
            error.to_dto().code,
            InstallerErrorCode::WindowsDeploymentFailed
        );
        leave_helper_gate(&gate, &released);
        assert!(matches!(
            *gate.lock().unwrap(),
            HelperGateState::Quarantined { .. }
        ));
        assert!(retained.upgrade().is_some());
        drop(gate);
        assert!(retained.upgrade().is_none());
    }

    #[test]
    fn only_reaped_unpinned_cli_failures_allow_immediate_gate_reentry() {
        for action in [
            GrokToolAction::Observe,
            GrokToolAction::Preflight,
            GrokToolAction::Install,
            GrokToolAction::Update,
        ] {
            for request in [
                UserHelperAction::GrokTool {
                    action,
                    expected_owner: None,
                },
                UserHelperAction::ClaudeTool { action },
            ] {
                assert!(can_release_failed_helper(request, false, true));
                assert!(!can_release_failed_helper(request, false, false));
                assert!(!can_release_failed_helper(request, true, true));
            }
        }
        assert!(!can_release_failed_helper(
            UserHelperAction::CodexMsixInstall,
            false,
            true
        ));
    }
}
