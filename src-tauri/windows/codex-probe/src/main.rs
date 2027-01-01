//! Isolated, read-only C1 diagnostic. No registration, persistence or adoption.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
const _: &str = env!(
    "FY_PROBE_MANIFEST",
    "The Windows probe requires MSVC to embed the asInvoker manifest."
);

mod event;
#[path = "../../../src/session_manager/providers/codex/experience_hook.rs"]
mod experience_hook;
#[cfg(any(target_os = "windows", test))]
mod identity;
#[cfg(target_os = "windows")]
mod native;

use event::Observation;
use serde::Serialize;
use std::{
    io::{self, Write},
    sync::mpsc,
    thread,
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Preflight,
    UnverifiedStdin,
    SyntheticReplay,
    Submit,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Desktop {
    Synthetic,
    #[cfg(target_os = "macos")]
    Unsupported,
    #[cfg(any(target_os = "windows", test))]
    Windows(identity::Check),
}

#[derive(Serialize)]
struct Diagnostic {
    desktop: Desktop,
    event: Observation,
}

fn observe(mode: Mode) -> (Diagnostic, serde_json::Value) {
    let mut response = serde_json::json!({});
    let mut read = || {
        if mode == Mode::Submit {
            let (event, reply) = event::submit(io::stdin().lock());
            response = reply;
            event
        } else {
            event::inspect(io::stdin().lock())
        }
    };
    if mode == Mode::SyntheticReplay {
        return (
            Diagnostic {
                desktop: Desktop::Synthetic,
                event: event::inspect(io::stdin().lock()),
            },
            response,
        );
    }
    #[cfg(target_os = "windows")]
    {
        let diagnostic =
            identity::check(mode, native::snapshot, native::notification_hints, || {
                if native::stdin_is_pipe() {
                    read()
                } else {
                    Observation::InputUnavailable
                }
            });
        if !matches!(
            diagnostic.desktop,
            Desktop::Windows(identity::Check::UnelevatedShellMatch(_))
        ) {
            response = serde_json::json!({});
        }
        (diagnostic, response)
    }
    #[cfg(target_os = "macos")]
    {
        let event = if mode == Mode::Submit {
            read()
        } else {
            Observation::NotRead
        };
        (
            Diagnostic {
                desktop: Desktop::Unsupported,
                event,
            },
            response,
        )
    }
}

fn main() {
    // Never forward errors, argument values or raw events to the hook host.
    std::panic::set_hook(Box::new(|_| {}));
    let mut args = std::env::args_os().skip(1);
    let mode = match (args.next().as_deref().and_then(|s| s.to_str()), args.next()) {
        (Some("--preflight"), None) => Some(Mode::Preflight),
        (Some("--submit"), None) => Some(Mode::Submit),
        (Some("--observe"), None) => Some(Mode::UnverifiedStdin),
        (Some("--replay"), None) => Some(Mode::SyntheticReplay),
        _ => None,
    };
    let mut response = serde_json::json!({});
    if let Some(mode) = mode {
        // Cover the native calls and an incomplete stdin pipe with one deadline.
        // This process handles exactly one event. It never joins a stuck reader.
        let (send, recv) = mpsc::sync_channel(1);
        let _worker = thread::Builder::new().spawn(move || {
            let _ = send.send(observe(mode));
        });
        let result = recv.recv_timeout(Duration::from_millis(750));
        let diagnostic = match result {
            Ok((value, reply)) => {
                response = reply;
                serde_json::json!(value)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => serde_json::json!("timeout"),
            Err(mpsc::RecvTimeoutError::Disconnected) => serde_json::json!("unavailable"),
        };
        let _ = writeln!(
            io::stderr().lock(),
            "{}",
            serde_json::json!({
                "diagnostic_only": mode, "result": diagnostic
            })
        );
    }
    // Always send a JSON object. Plain stdout would become a developer message.
    let _ = writeln!(io::stdout().lock(), "{response}");
}
