use super::*;

fn sample() -> Snapshot {
    let token = || Token {
        sid: vec![1],
        session: 3,
        elevated: false,
    };
    Snapshot {
        process: token(),
        shell: token(),
        pid: 5,
        window: 6,
    }
}

fn inspect(input: Option<Snapshot>, expected: Check) {
    let mut s = input;
    let result = check(
        Mode::UnverifiedStdin,
        || s.take(),
        || panic!("no notification query"),
        || panic!("no stdin read"),
    );
    assert!(matches!(result.desktop, Desktop::Windows(value) if value == expected));
    assert_eq!(result.event, Observation::NotRead);
}

#[test]
fn unavailable_user_or_shell_never_reads() {
    inspect(None, Check::Unavailable);
    let mut s = sample();
    s.process.sid.clear();
    inspect(Some(s), Check::Unavailable);
    let mut s = sample();
    s.window = 0;
    inspect(Some(s), Check::Unavailable);
}

#[test]
fn either_elevated_token_or_both_are_rejected() {
    for (process, shell) in [(true, false), (false, true), (true, true)] {
        let mut s = sample();
        s.process.elevated = process;
        s.shell.elevated = shell;
        inspect(Some(s), Check::Elevated);
    }
}

#[test]
fn mismatched_user_session_or_service_session_never_reads() {
    let mut s = sample();
    s.shell.sid = vec![2];
    inspect(Some(s), Check::ShellMismatch);
    let mut s = sample();
    s.shell.session = 4;
    inspect(Some(s), Check::ShellMismatch);
    let mut s = sample();
    s.shell.session = 0;
    s.process.session = 0;
    inspect(Some(s), Check::ShellMismatch);
}

#[test]
fn changed_or_lost_shell_discards_observation() {
    let mut next_window = sample();
    next_window.window += 1;
    let mut new_user = sample();
    new_user.process.sid = vec![2];
    new_user.shell.sid = vec![2];
    for after in [Some(next_window), Some(new_user), None] {
        let mut states = [Some(sample()), after].into_iter();
        let result = check(
            Mode::UnverifiedStdin,
            || states.next().unwrap(),
            || unreachable!(),
            || Observation::UnverifiedSubmit,
        );
        assert!(matches!(result.desktop, Desktop::Windows(Check::Changed)));
        assert_eq!(result.event, Observation::Discarded);
    }
}

#[test]
fn preflight_only_reports_hints_and_never_reads() {
    let hints = || Hints {
        shell_accepts_notifications: Some(true),
        explicit_app_id_observed: false,
    };
    let result = check(Mode::Preflight, || Some(sample()), hints, || unreachable!());
    assert!(
        matches!(result.desktop, Desktop::Windows(Check::UnelevatedShellMatch(Some(value))) if value == hints())
    );
    assert_eq!(result.event, Observation::NotRead);
}

#[test]
fn ordinary_user_match_never_authenticates_event() {
    let result = check(
        Mode::UnverifiedStdin,
        || Some(sample()),
        || unreachable!(),
        || Observation::UnverifiedSubmit,
    );
    assert!(matches!(
        result.desktop,
        Desktop::Windows(Check::UnelevatedShellMatch(None))
    ));
    assert_eq!(result.event, Observation::UnverifiedSubmit);
}
