//! Rebuild the index from the local catalogue, never from caller-provided IDs.
//! A journal reservation with no committed postimage remains pending.
use super::*;
use crate::services::snapshot_domains::ManagedSnapshotDomain;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Proof {
    database: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
    // Only new reservations can prove that the writer never began. Legacy
    // evidence and any operation which crossed the write barrier default off.
    #[serde(default)]
    pub(crate) unstarted: bool,
    preferences: bool,
    cells: Vec<(String, String, bool)>,
    pub(super) snapshot: Option<String>,
}

fn hash(operation: &str, value: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(operation.as_bytes());
    digest.update(value.as_bytes());
    format!("{:x}", digest.finalize())
}

fn database(state: &AppState, id: &str) -> Result<String, AppError> {
    database_scope(&state.db, id)
}

fn database_scope(db: &Database, id: &str) -> Result<String, AppError> {
    let path = change_snapshot::business_database_identity(db)?;
    let incarnation = db
        .get_setting(Database::ROUTE_INCARNATION)?
        .unwrap_or_default();
    Ok(hash(id, &format!("{path}\0{incarnation}")))
}

// Inspect the encrypted inbox without rebuilding or applying a projection.
// A pending preconfiguration and a live assignment own the same cell. A
// definition edit can affect every target of the same MCP server.
pub(crate) enum AssignmentTarget<'a> {
    Cells {
        skill: bool,
        cells: &'a [Cell],
    },
    Definition(&'a str),
    Skill {
        id: &'a str,
        target: Option<&'a str>,
    },
}

fn pending_proofs(
    db: &Database,
    skill: bool,
    reserving: Option<&str>,
) -> Result<Vec<(String, Proof)>, AppError> {
    let mut proofs = Vec::new();
    for id in change_snapshot::pending_assignment_ids()? {
        if reserving == Some(id.as_str()) {
            continue;
        }
        let receipt = receipts::lookup_operation(&id)?.ok_or_else(invalid)?;
        if receipt.state != ItemState::PendingVerification
            || (receipt.target_id == "skill.bulk") != skill
        {
            continue;
        }
        let proof = receipt.assignment.ok_or_else(invalid)?;
        if proof.database != database_scope(db, &id)? {
            continue;
        }
        proofs.push((id, proof));
    }
    Ok(proofs)
}

pub(crate) fn pending_mcp_entries<'a>(
    db: &Database,
    target: McpTargetId,
    ids: impl Iterator<Item = &'a str> + Clone,
) -> Result<HashSet<&'a str>, AppError> {
    let mut blocked = change_snapshot::pending_mcp_heads(db, ids.clone())?;
    for (id, proof) in pending_proofs(db, false, None)? {
        let keys = proof
            .cells
            .iter()
            .filter(|(_, app, _)| app == target.as_str())
            .map(|(key, _, _)| key)
            .collect::<HashSet<_>>();
        if !keys.is_empty() {
            blocked.extend(
                ids.clone()
                    .filter(|server| keys.contains(&hash(&id, server))),
            );
        }
    }
    Ok(blocked)
}

impl AssignmentTarget<'_> {
    pub(crate) fn check(&self, db: &Database, reserving: Option<&str>) -> Result<(), AppError> {
        if let Self::Cells {
            skill: false,
            cells,
        } = self
        {
            if !change_snapshot::pending_mcp_heads(db, cells.iter().map(|c| c.id.as_str()))?
                .is_empty()
            {
                return Err(AppError::Conflict(
                    "服务更改尚未核对，请先检查变更历史。".into(),
                ));
            }
        }
        let skill = matches!(self, Self::Cells { skill: true, .. } | Self::Skill { .. });
        for (id, proof) in pending_proofs(db, skill, reserving)? {
            let overlaps = match self {
                Self::Cells { cells, .. } => {
                    let requested = cells
                        .iter()
                        .map(|cell| (hash(&id, &cell.id), &cell.target))
                        .collect::<HashSet<_>>();
                    proof
                        .cells
                        .iter()
                        .any(|(key, target, _)| requested.contains(&(key.clone(), target)))
                }
                Self::Skill {
                    id: resource,
                    target,
                } => {
                    let key = hash(&id, resource);
                    proof.cells.iter().any(|(previous, app, _)| {
                        previous == &key && target.is_none_or(|selected| app == selected)
                    })
                }
                Self::Definition(server) => {
                    let key = hash(&id, server);
                    proof.cells.iter().any(|(previous, _, _)| previous == &key)
                }
            };
            if overlaps {
                return Err(AppError::Conflict(
                    "上次分配结果尚未核对，请先核对后再操作。".into(),
                ));
            }
        }
        Ok(())
    }
}

impl Proof {
    pub(crate) fn mark_published(&mut self, id: &str) -> Result<(), AppError> {
        if self.unstarted || self.snapshot.is_some() {
            return Err(invalid());
        }
        self.snapshot = Some(id.to_owned());
        Ok(())
    }

    pub(super) fn new(
        request: &Request,
        state: &AppState,
        write: &WriteRequest,
    ) -> Result<Self, AppError> {
        let id = &request.operation_id;
        Ok(Self {
            database: database(state, id)?,
            revision: Some(write.expected_revision.clone()),
            unstarted: true,
            preferences: request.preconfigure_only,
            cells: request
                .operations
                .iter()
                .map(|c| (hash(id, &c.id), c.target.clone(), c.enabled))
                .collect(),
            snapshot: None,
        })
    }

    // Missing catalogue entries are a conflict, never a licence to substitute
    // another ID. Only the recovery UI may receive a partial list.
    fn identify(
        &self,
        state: &AppState,
        receipt: &OperationReceipt,
    ) -> Result<(Request, usize), AppError> {
        let op = &receipt.operation_id;
        if self.database != database(state, op)?
            || self.cells.len() != receipt.items.len()
            || self.cells.len() != receipt.submitted_count
            || !(1..=512).contains(&self.cells.len())
            || receipt
                .items
                .iter()
                .enumerate()
                .any(|(index, item)| index != item.index)
        {
            return Err(invalid());
        }
        let ids: Vec<_> = match receipt.target_id.as_str() {
            "mcp.bulk" | "mcp.toggle" => state.db.get_all_mcp_servers()?.into_keys().collect(),
            // An unchanged target-directory Skill has no database row. Resolve
            // only the recorded IDs from the same read-only list as the editor.
            "skill.bulk" if !self.preferences => skill::SkillService::get_all_installed(&state.db)
                .map_err(|_| invalid())?
                .into_iter()
                .map(|item| item.id)
                .collect(),
            "skill.bulk" => state.db.get_all_installed_skills()?.into_keys().collect(),
            _ => return Err(invalid()),
        };
        let index: HashMap<_, _> = ids.into_iter().map(|id| (hash(op, &id), id)).collect();
        let operations = self
            .cells
            .iter()
            .filter_map(|(key, target, enabled)| {
                Some(Cell {
                    id: index.get(key)?.clone(),
                    target: target.clone(),
                    enabled: *enabled,
                    expected_identity: None,
                })
            })
            .collect::<Vec<_>>();
        let missing = self.cells.len() - operations.len();
        let request = Request {
            operation_id: op.clone(),
            target_id: receipt.target_id.clone(),
            operations,
            preconfigure_only: self.preferences,
        };
        if !request.operations.is_empty() {
            request.validate()?;
        }
        Ok((request, missing))
    }
}

// The caller holds the assignment locks through the final acknowledgement.
fn projection_matches(
    state: &AppState,
    receipt: &OperationReceipt,
    proof: &Proof,
    request: &Request,
) -> Result<bool, AppError> {
    let snapshot = proof.snapshot.as_deref();
    if proof.database != database(state, &receipt.operation_id)? {
        return Err(invalid());
    }
    if let Some(id) = snapshot {
        match change_snapshot::assignment_current(id, &ManagedSnapshotDomain(state)) {
            Ok(true) => (),
            Ok(false) | Err(AppError::Conflict(_)) => return Ok(false),
            Err(error) => return Err(error),
        }
    }
    let observed = match request.inspect(state) {
        Err(AppError::Conflict(_)) => return Ok(false),
        value => value?,
    };
    if observed.changes.contains(&true) || observed.drift.contains(&true) {
        return Ok(false);
    }
    if snapshot.is_none() {
        let fresh = request.ticket(state, &observed, receipt.preview_id.clone())?;
        return Ok(proof.revision.as_deref() == Some(&fresh.expected_revision));
    }
    Ok(true)
}

// No write, new preview, or replay is allowed while resolving a receipt.
fn resolve_receipt(
    state: &AppState,
    receipt: &mut OperationReceipt,
    proof: &Proof,
    request: &Request,
) -> Result<(), AppError> {
    use ItemState::*;
    let snapshot = proof.snapshot.as_deref();
    if snapshot.is_none() && receipt.state != Unchanged {
        if proof.unstarted
            && receipt.state == PendingVerification
            && receipt.items.iter().all(|i| !i.committed)
        {
            // A full journal reservation precedes the first side effect.
            // The writer lease and authenticated re-read were checked by
            // the caller. No inference is made from coincident file bytes.
            receipt.state = Failed;
            receipt.failed_count = receipt.items.len();
            receipt.pending_verification_count = 0;
            for item in &mut receipt.items {
                item.state = Failed;
            }
        }
        return Ok(());
    }
    if !projection_matches(state, receipt, proof, request)? {
        // A proved divergence releases the old verification lock and requires
        // a new preview. I/O failures above never grant permission to retry.
        receipt.state = Conflict;
        receipt.snapshot_id = None;
        receipt.confirmed_net_changed_count = 0;
        receipt.pending_verification_count = 0;
        receipt.failed_count = 0;
        receipt.conflict_count = receipt.items.len();
        for item in &mut receipt.items {
            item.state = Conflict;
            item.snapshot_id = None;
            item.committed = false;
        }
        return Ok(());
    }
    let Some(snapshot) = snapshot else {
        return Ok(());
    };
    if receipt.pending_verification_count == 0 {
        return Ok(());
    }
    for item in &mut receipt.items {
        if item.state != PendingVerification {
            continue;
        }
        item.state = if item.committed {
            item.snapshot_id = Some(snapshot.to_owned());
            receipt.confirmed_net_changed_count += 1;
            Confirmed
        } else {
            Unchanged
        };
        receipt.pending_verification_count -= 1;
    }
    if receipt.confirmed_net_changed_count > 0 {
        receipt.state = Confirmed;
        receipt.snapshot_id = Some(snapshot.to_owned());
    } else {
        receipt.state = Unchanged;
    }
    Ok(())
}

// A stale list row cannot be acknowledged while its original writer is
// active. Keep the lease until the delivery token is checked and removed.
fn review_guard(
    receipt: &OperationReceipt,
    proof: &Proof,
) -> Result<Option<change_snapshot::PrivateLease>, AppError> {
    let lease = match change_snapshot::assignment_lease() {
        Ok(lease) => lease,
        Err(AppError::Io { source, .. }) if change_snapshot::assignment_busy(&source) => {
            return Ok(None)
        }
        Err(err) => return Err(err),
    };
    let Some(mut current) = receipts::lookup_operation(&receipt.operation_id)? else {
        return Err(invalid());
    };
    if current.assignment.take().as_ref() != Some(proof) || current != *receipt {
        return Ok(None);
    }
    Ok(Some(lease))
}

pub(crate) fn lookup(state: &AppState, id: &str, resolve: bool) -> Result<Option<Value>, AppError> {
    let Some(mut receipt) = receipts::lookup_operation(id)? else {
        return Ok(None);
    };
    let Some(proof) = receipt.assignment.take() else {
        if resolve {
            return Err(invalid());
        }
        return Ok(Some(json!(receipt)));
    };
    let (request, missing) = proof.identify(state, &receipt)?;
    if missing != 0 {
        return Err(invalid());
    }
    let lease = if receipt.state == ItemState::PendingVerification {
        review_guard(&receipt, &proof)?
    } else {
        None
    };
    if receipt.state != ItemState::PendingVerification || lease.is_some() {
        request.locked(state, || {
            resolve_receipt(state, &mut receipt, &proof, &request)
        })?;
    }
    if !resolve {
        return Ok(Some(json!(receipt)));
    }
    let ids: Vec<_> = request.operations.iter().map(|cell| &cell.id).collect();
    Ok(Some(
        json!({"receipt":receipt,"ids":ids,"preconfigureOnly":request.preconfigure_only}),
    ))
}

pub(crate) fn pending(state: &AppState, kind: &str) -> Result<Vec<Value>, AppError> {
    if !matches!(kind, "mcp" | "skill") {
        return Err(invalid());
    }
    let mut rows = Vec::new();
    for id in change_snapshot::pending_assignment_ids()? {
        let mut receipt = receipts::lookup_operation(&id)?.ok_or_else(invalid)?;
        if (receipt.target_id == "skill.bulk") != (kind == "skill") {
            continue;
        }
        let proof = receipt.assignment.take().ok_or_else(invalid)?;
        if proof.database != database(state, &id)? {
            continue;
        }
        rows.push(review(state, receipt, &proof, Review::List)?);
    }
    Ok(rows)
}

enum Review<'a> {
    List,
    Acknowledge(Option<&'a str>),
}

// Bound to the operation ID, final state, snapshot and exact cell set.
// Only an observed result may be removed, never a new or pending result.
pub(crate) fn delivery_id(record: &Value) -> String {
    hash("assignment-delivery/v1", &record.to_string())
}

// Both list and acknowledgement return the same shape. Recompute it from the
// authenticated journal: a page that saw a successful list must still learn
// about a later external edit. Never infer a new change from a matching flag.
fn review(
    state: &AppState,
    mut receipt: OperationReceipt,
    proof: &Proof,
    review: Review<'_>,
) -> Result<Value, AppError> {
    use ItemState::*;
    let guard = if receipt.state == PendingVerification {
        review_guard(&receipt, proof)?
    } else {
        None
    };
    // Resolve IDs before locking: scanning unmanaged Skills needs a read lock.
    let (request, missing) = proof.identify(state, &receipt)?;
    request.locked(state, || {
        if proof.database != database(state, &receipt.operation_id)? {
            return Err(invalid());
        }
        if receipt.state == PendingVerification && guard.is_none() {
            if matches!(review, Review::Acknowledge(_)) {
                return Err(invalid());
            }
            return review_record(&request, &receipt, missing);
        }
        if missing > 0 {
            if receipt.state != PendingVerification || proof.unstarted || proof.snapshot.is_some() {
                receipt.state = Conflict;
            }
        } else if resolve_receipt(state, &mut receipt, proof, &request).is_err() {
            // Unknown is not evidence of drift. Leave the reference retriable.
            receipt.state = PendingVerification;
        }
        let record = review_record(&request, &receipt, missing)?;
        if let Review::Acknowledge(delivered) = review {
            if receipt.state == PendingVerification {
                return Err(invalid());
            }
            if let Some(delivered) = delivered {
                if delivered != delivery_id(&record) {
                    return Err(invalid());
                }
                change_snapshot::acknowledge_assignment(&receipt.operation_id)?;
            }
        }
        Ok(record)
    })
}

fn review_record(
    request: &Request,
    receipt: &OperationReceipt,
    missing: usize,
) -> Result<Value, AppError> {
    let confirmed = receipt.state == ItemState::Confirmed;
    let snapshot = receipt.snapshot_id.as_deref().filter(|_| confirmed);
    let changed: Vec<_> = receipt
        .items
        .iter()
        .filter(|item| confirmed && item.state == ItemState::Confirmed && item.committed)
        .map(|item| item.index)
        .collect();
    if confirmed
        && (changed.is_empty()
            || changed.len() != receipt.confirmed_net_changed_count
            || snapshot.is_none())
    {
        return Err(invalid());
    }
    let operations: Vec<_> = request
        .operations
        .iter()
        .map(|c| json!({"id": c.id, "target": c.target, "enabled": c.enabled}))
        .collect();
    Ok(json!({
        "operationId": receipt.operation_id,
        "targetId": receipt.target_id,
        "operations": operations,
        "preconfigureOnly": request.preconfigure_only,
        "state": receipt.state,
        "snapshotId": snapshot,
        "changedIndices": changed,
        "missingCount": missing
    }))
}

pub(crate) fn acknowledge(
    state: &AppState,
    id: &str,
    delivered: Option<&str>,
) -> Result<Value, AppError> {
    let mut receipt = receipts::lookup_operation(id)?.ok_or_else(invalid)?;
    let proof = receipt.assignment.take().ok_or_else(invalid)?;
    review(state, receipt, &proof, Review::Acknowledge(delivered))
}
