//! Ephemeral comparisons only. Tokens, SIDs, session and Shell IDs are not
//! serializable and are discarded before returning to the caller.
use super::{Desktop, Diagnostic, Mode, Observation};
use serde::Serialize;

#[derive(PartialEq, Eq)]
pub(super) struct Token {
    pub sid: Vec<u8>,
    pub session: u32,
    pub elevated: bool,
}

#[derive(PartialEq, Eq)]
pub(super) struct Snapshot {
    pub process: Token,
    pub shell: Token,
    pub window: usize,
    pub pid: u32,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(super) struct Hints {
    // Neither signal proves toast permission, delivery, or cold activation.
    pub shell_accepts_notifications: Option<bool>,
    pub explicit_app_id_observed: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Check {
    Unavailable,
    Elevated,
    ShellMismatch,
    Changed,
    UnelevatedShellMatch(Option<Hints>),
}

fn verify(snapshot: Option<Snapshot>) -> Result<Snapshot, Check> {
    let s = snapshot.ok_or(Check::Unavailable)?;
    if s.process.elevated || s.shell.elevated {
        return Err(Check::Elevated);
    }
    if s.pid == 0 || s.window == 0 || s.process.sid.is_empty() || s.shell.sid.is_empty() {
        return Err(Check::Unavailable);
    }
    if s.process.session == 0 || s.process != s.shell {
        return Err(Check::ShellMismatch);
    }
    Ok(s)
}

pub(super) fn check(
    mode: Mode,
    mut snapshot: impl FnMut() -> Option<Snapshot>,
    hints: impl FnOnce() -> Hints,
    read: impl FnOnce() -> Observation,
) -> Diagnostic {
    let before = match verify(snapshot()) {
        Ok(s) => s,
        Err(reason) => {
            return Diagnostic {
                desktop: Desktop::Windows(reason),
                event: Observation::NotRead,
            }
        }
    };
    let (hints, event) = match mode {
        Mode::UnverifiedStdin | Mode::Submit => (None, read()),
        Mode::Preflight => (Some(hints()), Observation::NotRead),
        Mode::SyntheticReplay => unreachable!(),
    };
    if verify(snapshot()).as_ref() != Ok(&before) {
        // The result cannot be attributed to the same desktop any more.
        return Diagnostic {
            desktop: Desktop::Windows(Check::Changed),
            event: if mode == Mode::Preflight {
                Observation::NotRead
            } else {
                Observation::Discarded
            },
        };
    }
    Diagnostic {
        desktop: Desktop::Windows(Check::UnelevatedShellMatch(hints)),
        event,
    }
}

#[cfg(test)]
mod tests;
