//! Windows helper observation and single-lifetime gate semantics.
use crate::codex_desktop::error::{InstallerError, InstallerErrorCode};
use fyagent_user_helper::{GrokToolAction, UserHelperAction};
use std::{
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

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

pub(super) fn read_only_request(action: UserHelperAction) -> bool {
    matches!(
        action,
        UserHelperAction::GrokTool {
            action: GrokToolAction::Observe | GrokToolAction::Preflight,
            ..
        } | UserHelperAction::ClaudeTool {
            action: GrokToolAction::Observe | GrokToolAction::Preflight
        }
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReadOnlyFailureDisposition {
    ReleaseGate,
    Quarantine,
}

/// Decides whether a post-admission helper failure may safely release the
/// single helper gate back to `Idle`.
///
/// Only read-only requests (`Observe` / `Preflight`) that hold no package pin
/// or bridge and whose child process exit has been confirmed may release the
/// gate. Write actions, pinned lifetimes, and unreaped children always fail
/// closed into quarantine.
pub(super) fn read_only_failure_disposition(
    action: UserHelperAction,
    has_package_resources: bool,
    process_reaped: bool,
) -> ReadOnlyFailureDisposition {
    if read_only_request(action) && !has_package_resources && process_reaped {
        ReadOnlyFailureDisposition::ReleaseGate
    } else {
        ReadOnlyFailureDisposition::Quarantine
    }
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
    fn only_observe_and_preflight_may_return_after_quarantine() {
        for (action, allowed) in [
            (GrokToolAction::Observe, true),
            (GrokToolAction::Preflight, true),
            (GrokToolAction::Install, false),
            (GrokToolAction::Update, false),
        ] {
            assert_eq!(
                read_only_request(UserHelperAction::GrokTool {
                    action,
                    expected_owner: None
                }),
                allowed
            );
            assert_eq!(
                read_only_request(UserHelperAction::ClaudeTool { action }),
                allowed
            );
        }
        assert!(!read_only_request(UserHelperAction::CodexMsixInstall));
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
    fn read_only_failure_releases_gate_only_when_unpinned_and_reaped() {
        for action in [
            UserHelperAction::GrokTool {
                action: GrokToolAction::Observe,
                expected_owner: None,
            },
            UserHelperAction::GrokTool {
                action: GrokToolAction::Preflight,
                expected_owner: None,
            },
            UserHelperAction::ClaudeTool {
                action: GrokToolAction::Observe,
            },
            UserHelperAction::ClaudeTool {
                action: GrokToolAction::Preflight,
            },
        ] {
            assert_eq!(
                read_only_failure_disposition(action, false, true),
                ReadOnlyFailureDisposition::ReleaseGate
            );
            assert_eq!(
                read_only_failure_disposition(action, false, false),
                ReadOnlyFailureDisposition::Quarantine
            );
            assert_eq!(
                read_only_failure_disposition(action, true, true),
                ReadOnlyFailureDisposition::Quarantine
            );
        }

        for write_action in [
            UserHelperAction::GrokTool {
                action: GrokToolAction::Install,
                expected_owner: None,
            },
            UserHelperAction::GrokTool {
                action: GrokToolAction::Update,
                expected_owner: None,
            },
            UserHelperAction::ClaudeTool {
                action: GrokToolAction::Install,
            },
            UserHelperAction::ClaudeTool {
                action: GrokToolAction::Update,
            },
            UserHelperAction::CodexMsixInstall,
        ] {
            assert_eq!(
                read_only_failure_disposition(write_action, false, true),
                ReadOnlyFailureDisposition::Quarantine
            );
        }
    }

    #[test]
    fn released_read_only_failure_allows_immediate_subsequent_gate_entry() {
        let gate = Mutex::new(HelperGateState::<()>::Idle);
        let released = Condvar::new();
        enter_helper_gate(&gate, &released, Duration::ZERO).unwrap();
        assert_eq!(
            read_only_failure_disposition(
                UserHelperAction::GrokTool {
                    action: GrokToolAction::Observe,
                    expected_owner: None,
                },
                false,
                true,
            ),
            ReadOnlyFailureDisposition::ReleaseGate
        );
        leave_helper_gate(&gate, &released);
        assert!(matches!(*gate.lock().unwrap(), HelperGateState::Idle));

        // Subsequent scan or install must acquire the gate immediately instead
        // of hitting a permanent process-wide quarantine.
        enter_helper_gate(&gate, &released, Duration::ZERO)
            .expect("released read-only failure must not permanently quarantine the gate");
        leave_helper_gate(&gate, &released);
    }
}
