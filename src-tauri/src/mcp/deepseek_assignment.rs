//! Single-row desktop MCP writes. The native caller holds the current desktop
//! lock from the second read through the single editor call and re-open.
use super::{
    deepseek_edit::{plan_add_server, plan_remove_server, verified_owner, ManagedRow},
    deepseek_harness::{verify, Identity, Op, Origin, Patch, Probe, Snapshot, Target, Verdict},
};
use crate::{
    scoped_assignment::{
        self as ledger, Authority, Entry, Intent, Kind, Observation, Preview, Product, Receipt,
        Status, WriteOutcome,
    },
    AppError, Database,
};
use serde_json::Value;

#[derive(Clone, Copy)]
pub struct Desktop<'a> {
    pub account: &'a str,
    pub root_identity: &'a str,
    pub authority: Authority,
    pub snapshot: Snapshot<'a>,
    /// The native row incarnation, not its reusable display name.
    pub row_identity: Option<&'a str>,
}

pub enum RowEdit {
    Insert(Value),
    Remove(String),
}

pub struct DesktopPlan<'a> {
    target: Target<'a>,
    before: Snapshot<'a>,
    preview: Preview,
    edit: RowEdit,
}
impl DesktopPlan<'_> {
    pub fn status(&self) -> Status {
        self.preview.status
    }
}

fn changed() -> AppError {
    AppError::Conflict("DeepSeek 的环境或工具设置已变化，请重新读取。".into())
}

impl<'a> Desktop<'a> {
    fn observation(self, target: Target<'a>, effective: bool) -> Result<Observation<'a>, AppError> {
        let snap = self.snapshot;
        let (Identity::Desktop(installation, "0.3.0-rc.4"), Patch::Clean(revision)) =
            (snap.identity, snap.patch)
        else {
            return Err(changed());
        };
        if snap.identity != target.reviewed_host
            || snap.profile != "desktop"
            || !self.authority.read
        {
            return Err(changed());
        }
        let hit = snap
            .entries
            .iter()
            .find(|v| v.name.eq_ignore_ascii_case(target.server));
        let entry = match (hit, self.row_identity) {
            (None, None) => Entry::Absent,
            (Some(row), Some(identity))
                if row.name == target.server
                    && row.origin == Origin::UserRow
                    && row.digest == target.digest =>
            {
                Entry::Personal {
                    digest: row.digest,
                    identity,
                    effective,
                }
            }
            _ => return Err(changed()),
        };
        Ok(Observation {
            product: Product::DeepSeekDesktop,
            kind: Kind::Mcp,
            version: "0.3.0-rc.4",
            installation,
            account: self.account,
            environment: snap.profile,
            root_identity: self.root_identity,
            resource_id: target.server,
            source_digest: target.digest,
            revision,
            entry,
            authority: self.authority,
        })
    }
}

pub enum RequestedEdit<'a> {
    Add(&'a Value),
    Withdraw(&'a ManagedRow),
}

pub fn preview_desktop<'a>(
    db: &Database,
    target: Target<'a>,
    live: Desktop<'a>,
    request: RequestedEdit<'_>,
) -> Result<DesktopPlan<'a>, AppError> {
    let before = live.snapshot;
    let native = live.observation(target, false)?;
    let (intent, edit) = match request {
        RequestedEdit::Add(spec) => (
            Intent::Assign,
            RowEdit::Insert(plan_add_server(target, before, before, spec).map_err(|_| changed())?),
        ),
        RequestedEdit::Withdraw(owner) => (
            Intent::Withdraw,
            RowEdit::Remove(
                plan_remove_server(target, before, before, owner).map_err(|_| changed())?,
            ),
        ),
    };
    Ok(DesktopPlan {
        target,
        before,
        preview: ledger::preview(db, &native, intent)?,
        edit,
    })
}

pub fn apply_desktop<'a>(
    db: &Database,
    plan: DesktopPlan<'_>,
    fresh: Desktop<'_>,
    edit_and_read: impl FnOnce(RowEdit) -> Result<(Desktop<'a>, Probe<'a>), AppError>,
) -> Result<(Receipt, Option<ManagedRow>), AppError> {
    let DesktopPlan {
        target,
        before,
        preview,
        edit,
    } = plan;
    if fresh.snapshot != before {
        return Err(changed());
    }
    let native = fresh.observation(target, false)?;
    let mut owner = None;
    let receipt = ledger::apply(db, &preview, &native, || {
        let (after, probe) = edit_and_read(edit)?;
        let effective = match (target.op, verify(target, before, after.snapshot, probe)) {
            (Op::Apply, Verdict::Receipt | Verdict::Requeried) => {
                owner = Some(
                    verified_owner(target, before, after.snapshot, probe).map_err(|_| changed())?,
                );
                true
            }
            // Store only the observed row, not an entitlement to remove it.
            (Op::Apply, Verdict::PendingReopen | Verdict::RequeryAfterDisconnect) => false,
            (Op::Withdraw, Verdict::Withdrawn) => true,
            _ => return Err(changed()),
        };
        Ok(WriteOutcome::observed(
            &after.observation(target, effective)?,
        ))
    })?;
    if receipt.status != Status::Applied {
        owner = None;
    }
    Ok((receipt, owner))
}

/// A client re-open can finish a pending assignment without inserting again.
/// A lost editor response never proves ownership. The observed row identity,
/// user, installation, version and original digest must match the stored claim.
pub fn verify_desktop(
    db: &Database,
    target: Target<'_>,
    before: Snapshot<'_>,
    live: Desktop<'_>,
    probe: Probe<'_>,
) -> Result<(Receipt, Option<ManagedRow>), AppError> {
    let proof = verified_owner(target, before, live.snapshot, probe).map_err(|_| changed())?;
    let receipt = ledger::reconcile(db, &live.observation(target, true)?)?;
    let owner = (receipt.status == Status::Applied).then_some(proof);
    Ok((receipt, owner))
}
