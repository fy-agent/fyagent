//! Native notification lifecycle. The host verifies the desktop grant and
//! activation source. An activation string on its own cannot approve anything.
use super::*;
use crate::codex_experience::{
    activation::{Action, Activation},
    card::{render, Card, CardKind},
    health::DeliveryHealth,
    Scope as VerifiedScope,
};
use chrono::Datelike;
use sha2::{Digest, Sha256};

pub struct Context<'a> {
    pub tenant: &'a str,
    pub revision: &'a str,
    pub scope: VerifiedScope<'a>,
}

pub struct Notice {
    pub card: Card,
    pub primary: Activation,
    pub secondary: Option<Activation>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    fault: Option<String>,
    suggested: BTreeSet<Uuid>,
    ticket: Option<Ticket>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ticket {
    receipt: Uuid,
    day: i32,
    epoch: Option<Uuid>,
    revision: Option<Uuid>,
    choice: Option<Choice>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    id: Uuid,
    version: u64,
    rule: Proposal,
}

impl Context<'_> {
    fn permits(&self, w: &Workspace) -> bool {
        let scope = &self.scope;
        crate::settings::codex_experience_enabled()
            && w.tenant.to_string() == self.tenant
            && w.id.to_string() == scope.project
            && scope.work_kind == "proposal"
            && !scope.desktop_user.trim().is_empty()
            && !scope.directory.trim().is_empty()
            && scope.grant_epoch > 0
            && w.source().ok().flatten().is_some_and(|s| {
                let route = s.selection();
                route.source_id == scope.account && route.revision == self.revision
            })
            && w.checked_project_book().is_ok()
    }

    fn key(&self, w: &Workspace) -> String {
        let binding = w.proposal_binding(self.revision);
        let context = corrections::context_key(&self.scope);
        let suffix = Sha256::digest(format!("{binding}/{context}"));
        w.memory_key(&format!("notice-{suffix:x}"))
    }
}

fn day() -> i32 {
    chrono::Local::now().date_naive().num_days_from_ce()
}

#[derive(Debug, PartialEq, Eq)]
pub enum Delivery {
    Quiet,
    Unconfirmed,
    Delivered,
}

/// Only a positive acknowledgement from the desktop counts as delivery.
/// Reserve first so a crash or lost acknowledgement cannot trigger a second send.
pub fn dispatch(
    db: Arc<Database>,
    live: &Context<'_>,
    idle: bool,
    health: DeliveryHealth,
    deliver: impl FnOnce(&Notice) -> bool,
) -> Delivery {
    dispatch_inner(db, live, idle, health, deliver).unwrap_or(Delivery::Unconfirmed)
}

fn dispatch_inner(
    db: Arc<Database>,
    live: &Context<'_>,
    idle: bool,
    health: DeliveryHealth,
    deliver: impl FnOnce(&Notice) -> bool,
) -> Result<Delivery> {
    let w = Workspace::open(db.clone())?;
    if !live.permits(&w) {
        return Ok(Delivery::Quiet);
    }
    let key = live.key(&w);
    let mut history = store::read::<History>(&key).map_err(storage)?;
    let state = &mut history.value;
    if health.stops_fault_alert() && state.fault.take().is_some() {
        state.ticket = None;
        history.stamp =
            Some(store::write(&key, history.stamp, state, || w.active()).map_err(storage)?);
    }
    if !idle || health == DeliveryHealth::InsufficientEvidence {
        return Ok(Delivery::Quiet);
    }
    let doc = w.load_memory()?;
    let context = corrections::context_key(&live.scope);
    let binding = w.proposal_binding(live.revision);
    let fault = health.is_proven_fault();
    let (kind, choice) = if fault {
        if !health.should_alert_fault(state.fault.as_deref().and_then(DeliveryHealth::from_id)) {
            return Ok(Delivery::Quiet);
        }
        (CardKind::Fault(health), None)
    } else {
        let choice = doc.library.drafts.iter().rev().find_map(|d| {
            let c = &d.capture;
            let id = Uuid::parse_str(&c.id).ok()?;
            if d.project != w.id
                || c.source.origin != Origin::Conversation
                || state.suggested.contains(&id)
                || doc.library.draft_context(&c.id) != Some(&context)
            {
                return None;
            }
            let rule = doc.library.suggestion(c, &binding)?;
            doc.library
                .available(w.id, &binding, rule)
                .then_some(Choice {
                    id,
                    version: c.revision,
                    rule,
                })
        });
        let Some(choice) = choice else {
            return Ok(Delivery::Quiet);
        };
        (
            match choice.rule {
                Proposal::Lead => CardKind::Lead,
                Proposal::Check => CardKind::Check,
            },
            Some(choice),
        )
    };
    let Some(card) = render(kind, &w.active_project_name()?) else {
        return Ok(Delivery::Quiet);
    };
    let receipt = Uuid::new_v4();
    let today = day();
    let user = Sha256::digest(live.scope.desktop_user.as_bytes()).into();
    if !db
        .reserve_experience_notice(user, today, receipt)
        .map_err(storage)?
    {
        return Ok(Delivery::Quiet);
    }
    let notice = Notice {
        card,
        primary: Activation {
            receipt,
            action: if fault {
                Action::Recheck
            } else {
                Action::Adopt
            },
        },
        secondary: (!fault).then_some(Activation {
            receipt,
            action: Action::Dismiss,
        }),
    };
    if !live.permits(&w)
        || w.load_memory()?.revision != doc.revision
        || !deliver(&notice)
        || !db
            .confirm_experience_notice(user, today, receipt)
            .map_err(storage)?
    {
        return Ok(Delivery::Unconfirmed);
    }
    if let Some(c) = &choice {
        state.suggested.retain(|id| {
            doc.library
                .drafts
                .iter()
                .any(|d| d.capture.id == id.to_string())
        });
        state.suggested.insert(c.id);
    } else {
        state.fault = Some(health.as_str().into());
    }
    state.ticket = Some(Ticket {
        receipt,
        day: today,
        epoch: w.scope,
        revision: doc.revision,
        choice,
    });
    let stamp = store::write(&key, history.stamp, state, || w.active()).map_err(storage)?;
    if store::read::<History>(&key).map_err(storage)?.stamp != Some(stamp) {
        return Err(PendingVerification);
    }
    Ok(Delivery::Delivered)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Adopted,
    Dismissed,
    Recheck,
    Ignored,
}

/// Re-open the active profile even after a cold launch. A desktop adapter
/// supplies independent click attestation, never a value from the URL.
pub fn activate(
    db: Arc<Database>,
    live: &Context<'_>,
    input: Activation,
    confirm_click: impl FnOnce(&Activation) -> bool,
) -> Decision {
    if !confirm_click(&input) {
        return Decision::Ignored;
    }
    apply(db, live, input).unwrap_or(Decision::Ignored)
}

fn apply(db: Arc<Database>, live: &Context<'_>, input: Activation) -> Result<Decision> {
    let w = Workspace::open(db)?;
    if !live.permits(&w) {
        return Err(Stale);
    }
    let key = live.key(&w);
    let mut history = store::read::<History>(&key).map_err(storage)?;
    let ticket = history.value.ticket.take().ok_or(Stale)?;
    if ticket.receipt != input.receipt || ticket.epoch != w.scope || ticket.day != day() {
        return Err(Stale);
    }
    let Some(choice) = ticket.choice else {
        if input.action != Action::Recheck {
            return Err(Stale);
        }
        store::write(&key, history.stamp, &history.value, || w.active()).map_err(storage)?;
        return Ok(Decision::Recheck);
    };
    let doc = w.load_memory()?;
    if doc.revision != ticket.revision
        || doc.library.draft_context(&choice.id.to_string())
            != Some(&corrections::context_key(&live.scope))
    {
        return Err(Stale);
    }
    let (id, version) = (choice.id, choice.version);
    let (change, result) = match input.action {
        Action::Adopt => (
            Change::AdoptProposal {
                id,
                version,
                proposal: choice.rule,
                proposal_source: w.proposal_binding(live.revision),
            },
            Decision::Adopted,
        ),
        Action::Dismiss => (Change::Dismiss { id, version }, Decision::Dismissed),
        Action::Recheck => return Err(Stale),
    };
    // The library revision is the single-use condition shared with the UI.
    w.edit_memory(EditMemory {
        expected_revision: ticket.revision,
        change,
    })?;
    Ok(result)
}
