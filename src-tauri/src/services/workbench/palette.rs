//! One window, one short-lived native clipboard grant. No clipboard string
//! crosses the desktop command boundary or enters the workbench draft store.
use super::{current, now, Focus, Result, Workspace};
use crate::services::change_plan::{
    palette::{self, Disposition, Intent},
    ChangeApplyOutcomeKind, ChangeJobEventHint, ChangeJobStatus,
};
use crate::services::selection_rewrite::RewriteError::{Stale, UnsafeInput};
use crate::{provider::Provider, store::AppState};
use serde::Serialize;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use uuid::Uuid;
use zeroize::Zeroizing;

const LIFE: Duration = Duration::from_secs(60);

#[derive(Clone)]
struct Binding {
    ticket: Uuid,
    order: Uuid,
    scope: Uuid,
    project: Uuid,
    focus: Focus,
    issued: Instant,
    expires: u64,
}
impl Binding {
    fn valid(&self, workspace: &Workspace) -> bool {
        self.scope == workspace.scope.unwrap_or_default()
            && self.project == workspace.id
            && current(&self.focus)
            && self.issued.elapsed() < LIFE
            && now() < self.expires
            && workspace.active()
    }
}

enum Phase {
    Waiting,
    Reading,
    Ready(Intent),
    Applying,
}
struct Session {
    binding: Binding,
    phase: Phase,
}
static SLOT: Mutex<Option<Session>> = Mutex::new(None);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    ticket: Uuid,
    order_id: Uuid,
    expires_at: u64,
    model: String,
    disposition: Disposition,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Receipt {
    order_id: Uuid,
    status: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct History {
    order_id: Uuid,
    created_at: i64,
    status: &'static str,
}

struct Release(Uuid);
impl Drop for Release {
    fn drop(&mut self) {
        cancel(self.0);
    }
}

fn slot() -> std::sync::MutexGuard<'static, Option<Session>> {
    SLOT.lock().unwrap_or_else(|e| e.into_inner())
}
pub(crate) fn clear() {
    *slot() = None;
}
pub(crate) fn cancel(ticket: Uuid) {
    let mut slot = slot();
    if slot.as_ref().is_some_and(|s| s.binding.ticket == ticket) {
        slot.take();
    }
}

impl Workspace {
    pub(crate) fn import_receipt(&self) -> Result<Vec<History>> {
        let contract = palette::contract(self.tenant, self.route, self.id);
        let jobs = self.db.palette_receipts(&contract).map_err(|_| Stale)?;
        if !self.active() {
            return Err(Stale);
        }
        jobs.into_iter()
            .map(|job| {
                Ok(History {
                    order_id: job.plan_id.parse().map_err(|_| Stale)?,
                    created_at: job.created_at,
                    status: match job.status {
                        ChangeJobStatus::Succeeded => "saved",
                        ChangeJobStatus::Cancelled => "rejected",
                        _ => "review",
                    },
                })
            })
            .collect()
    }
    pub(crate) fn begin_import(&self, focus: Focus) -> Result<Uuid> {
        let binding = Binding {
            ticket: Uuid::new_v4(),
            order: Uuid::new_v4(),
            scope: self.scope.ok_or(Stale)?,
            project: self.id,
            focus,
            issued: Instant::now(),
            expires: now() + LIFE.as_millis() as u64,
        };
        if !binding.valid(self) {
            return Err(Stale);
        }
        let ticket = binding.ticket;
        *slot() = Some(Session {
            binding,
            phase: Phase::Waiting,
        });
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(LIFE).await;
            cancel(ticket);
        });
        Ok(ticket)
    }

    pub(crate) fn preview_import(
        &self,
        state: &AppState,
        ticket: Uuid,
        read: impl FnOnce() -> Result<Zeroizing<String>>,
    ) -> Result<Preview> {
        let binding = {
            let mut guard = slot();
            let session = guard
                .as_mut()
                .filter(|s| s.binding.ticket == ticket && matches!(s.phase, Phase::Waiting))
                .ok_or(Stale)?;
            session.phase = Phase::Reading;
            session.binding.clone()
        };
        let result = (|| {
            if !binding.valid(self) {
                return Err(Stale);
            }
            let pending = || {
                binding.valid(self)
                    && slot().as_ref().is_some_and(|s| {
                        s.binding.ticket == ticket && matches!(s.phase, Phase::Reading)
                    })
            };
            let intent = Intent::read_for_review(state, || {
                if !pending() {
                    return None;
                }
                let text = read().ok()?;
                pending().then_some(text)
            })
            .map_err(|_| UnsafeInput)?;
            let (model, disposition) = intent.display().map_err(|_| UnsafeInput)?;
            if !binding.valid(self) {
                return Err(Stale);
            }
            let mut guard = slot();
            let session = guard
                .as_mut()
                .filter(|s| s.binding.ticket == ticket && matches!(s.phase, Phase::Reading))
                .ok_or(Stale)?;
            // Cancellation while parsing must never be able to restore the slot.
            if disposition == Disposition::Unchanged {
                guard.take();
            } else {
                session.phase = Phase::Ready(intent);
            }
            Ok(Preview {
                ticket,
                order_id: binding.order,
                expires_at: binding.expires,
                model,
                disposition,
            })
        })();
        if result.is_err() {
            cancel(ticket);
        }
        result
    }

    pub(crate) fn apply_import(
        &self,
        state: &AppState,
        ticket: Uuid,
        order_id: Uuid,
        build: impl FnOnce(&str, &str) -> Option<Provider>,
        observe: impl Fn(ChangeJobEventHint),
    ) -> Result<Receipt> {
        // The secret stays revocable while the transaction / provider locks
        // are contended. Only the lock holder can consume it, once.
        let binding = slot()
            .as_ref()
            .filter(|s| {
                s.binding.ticket == ticket
                    && s.binding.order == order_id
                    && matches!(s.phase, Phase::Ready(_))
            })
            .ok_or(Stale)?
            .binding
            .clone();
        let _release = Release(ticket);
        let valid =
            || binding.valid(self) && slot().as_ref().is_some_and(|s| s.binding.ticket == ticket);
        let claim = || {
            let mut guard = slot();
            let session = guard.as_mut().filter(|s| s.binding.ticket == ticket)?;
            match std::mem::replace(&mut session.phase, Phase::Applying) {
                Phase::Ready(intent) => Some(intent),
                _ => None,
            }
        };
        let contract = palette::contract(self.tenant, self.route, self.id);
        let status = match palette::apply(state, order_id, &contract, claim, valid, build, observe)
        {
            Ok(r) if r.kind == ChangeApplyOutcomeKind::Rejected => "rejected",
            Ok(r)
                if r.job
                    .as_ref()
                    .is_some_and(|j| j.status == ChangeJobStatus::Succeeded) =>
            {
                "saved"
            }
            _ => "review",
        };
        Ok(Receipt { order_id, status })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{main_focus, workspace};
    use super::*;
    #[test]
    #[serial_test::serial]
    fn palette515_project_focus_and_cancellation_invalidate_tickets_even_during_read() {
        let tmp = tempfile::tempdir().unwrap();
        let _guard = crate::config::TestHomeGuard::set(tmp.path());
        let w = workspace("https://synthetic.invalid");
        let state = AppState::new(w.db.clone());
        let t = w.begin_import(main_focus()).unwrap();
        let next = w.begin_import(main_focus()).unwrap();
        cancel(t);
        assert!(w
            .preview_import(&state, t, || panic!("stale read"))
            .is_err());
        let mut another = w.clone();
        another.id = Uuid::new_v4();
        assert!(another
            .preview_import(&state, next, || panic!("wrong project"))
            .is_err());
        let t = w.begin_import(main_focus()).unwrap();
        slot().as_mut().unwrap().binding.issued -= LIFE;
        assert!(w
            .preview_import(&state, t, || panic!("expired read"))
            .is_err());
        let t = w.begin_import(main_focus()).unwrap();
        super::super::focus_changed();
        assert!(w
            .preview_import(&state, t, || panic!("read after blur"))
            .is_err());
        let t = w.begin_import(main_focus()).unwrap();
        let preview = w.preview_import(&state, t, || {
            cancel(t);
            let sample = "OPENAI_API_KEY=sk-synthetic-palette-fixture\nOPENAI_BASE_URL=https://api.openai.com/v1\nOPENAI_MODEL=gpt-5";
            Ok(Zeroizing::new(sample.to_owned()))
        });
        assert!(preview.is_err());
        assert!(slot().is_none());
        assert!(w
            .preview_import(&state, t, || panic!("second read"))
            .is_err());
    }
}
