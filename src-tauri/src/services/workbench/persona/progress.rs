//! A token covers one reviewed plan. The cancellation gate is independent of
//! the writer lock so Stop can arrive while a blocking publish is in progress.
use super::{Instant, Uuid};
use serde::Serialize;
use std::sync::Mutex;

#[derive(Default)]
pub(crate) struct Control(Mutex<Option<(Uuid, bool)>>);

impl Control {
    pub(crate) fn arm(&self, token: Option<Uuid>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = token.map(|id| (id, false));
    }

    pub(crate) fn cancel(&self, token: Uuid) -> bool {
        let mut active = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((id, stop)) = active.as_mut() {
            if *id == token {
                *stop = true;
                return true;
            }
        }
        false
    }

    fn stopped(&self, token: Uuid, finish: bool) -> bool {
        let mut active = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some((id, stop)) = *active else {
            return true;
        };
        if id != token {
            return true;
        }
        if finish {
            *active = None;
        }
        stop
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Stage {
    Reading,
    Writing,
    Checking,
    Verified,
    Failed,
    Restoring,
    Restored,
    Finalizing,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Progress {
    pub(super) file_index: usize,
    pub(super) stage: Stage,
    pub(super) at_ms: u64,
}

pub(super) struct Run<'a> {
    start: Instant,
    token: Uuid,
    control: &'a Control,
    notify: &'a dyn Fn(Progress),
}

impl<'a> Run<'a> {
    pub(super) fn new(token: Uuid, control: &'a Control, notify: &'a dyn Fn(Progress)) -> Self {
        Self {
            start: Instant::now(),
            token,
            control,
            notify,
        }
    }
    pub(super) fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    pub(super) fn emit(&self, file_index: usize, stage: Stage) {
        (self.notify)(Progress {
            file_index,
            stage,
            at_ms: self.now(),
        });
    }
    pub(super) fn stopped(&self) -> bool {
        self.control.stopped(self.token, false)
    }
    // Seal the decision atomically with respect to a simultaneous Stop.
    pub(super) fn seal(&self) -> bool {
        self.control.stopped(self.token, true)
    }
}

impl Drop for Run<'_> {
    fn drop(&mut self) {
        self.seal();
    }
}
