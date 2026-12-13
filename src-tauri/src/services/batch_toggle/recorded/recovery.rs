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
    let path = change_snapshot::business_database_identity(&state.db)?;
    let incarnation = state
        .db
        .get_setting(Database::ROUTE_INCARNATION)?
        .unwrap_or_default();
    Ok(hash(id, &format!("{path}\0{incarnation}")))
}

impl Proof {
    pub(crate) fn mark_published(&mut self, id: &str) -> Result<(), AppError> {
        if self.snapshot.is_some() {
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
            preferences: request.preconfigure_only,
            cells: request
                .operations
                .iter()
                .map(|c| (hash(id, &c.id), c.target.clone(), c.enabled))
                .collect(),
            snapshot: None,
        })
    }

    fn request(&self, state: &AppState, receipt: &OperationReceipt) -> Result<Request, AppError> {
        let op = &receipt.operation_id;
        if self.database != database(state, op)? || self.cells.len() != receipt.items.len() {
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
            .map(|(key, target, enabled)| {
                Ok(Cell {
                    id: index.get(key).ok_or_else(invalid)?.clone(),
                    target: target.clone(),
                    enabled: *enabled,
                    expected_identity: None,
                })
            })
            .collect::<Result<Vec<_>, AppError>>()?;
        let request = Request {
            operation_id: op.clone(),
            target_id: receipt.target_id.clone(),
            operations,
            preconfigure_only: self.preferences,
        };
        request.validate()?;
        Ok(request)
    }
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
        return Ok(());
    }
    let current = request.locked(state, || {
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
    })?;
    if !current {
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
    let request = proof.request(state, &receipt)?;
    resolve_receipt(state, &mut receipt, &proof, &request)?;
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
        let request = match proof.request(state, &receipt) {
            Ok(request) => request,
            Err(AppError::InvalidInput(_)) if receipt.pending_verification_count == 0 => {
                // Removed catalogue entries no longer identify a safe cell.
                // Never reassign a missing item to a different row by position.
                continue;
            }
            Err(error) => return Err(error),
        };
        if resolve_receipt(state, &mut receipt, &proof, &request).is_err() {
            receipt.state = ItemState::PendingVerification;
            receipt.snapshot_id = None;
        }
        let operations: Vec<_> = request
            .operations
            .iter()
            .map(|c| json!({"id":c.id,"target":c.target,"enabled":c.enabled}))
            .collect();
        let snapshot = if receipt.state == ItemState::Confirmed {
            receipt.snapshot_id
        } else {
            None
        };
        rows.push(json!({"operationId":id,"targetId":receipt.target_id,"operations":operations,
            "preconfigureOnly":request.preconfigure_only,"state":receipt.state,"snapshotId":snapshot}));
    }
    Ok(rows)
}

pub(crate) fn acknowledge(state: &AppState, id: &str) -> Result<(), AppError> {
    let mut receipt = receipts::lookup_operation(id)?.ok_or_else(invalid)?;
    let proof = receipt.assignment.take().ok_or_else(invalid)?;
    let request = proof.request(state, &receipt)?;
    resolve_receipt(state, &mut receipt, &proof, &request)?;
    if receipt.state == ItemState::PendingVerification {
        return Err(invalid());
    }
    change_snapshot::acknowledge_assignment(id)
}
