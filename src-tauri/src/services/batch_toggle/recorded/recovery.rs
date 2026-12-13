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

    pub(super) fn new(request: &Request, state: &AppState) -> Result<Self, AppError> {
        let id = &request.operation_id;
        Ok(Self {
            database: database(state, id)?,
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

// This path has no writer. In particular it never issues another preview, changes
// a snapshot or treats a matching DB flag as proof of a successful mutation.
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
    let recheck = receipt.pending_verification_count != 0 && proof.snapshot.is_some();
    if !resolve && proof.snapshot.is_none() {
        return Ok(Some(json!(receipt)));
    }
    let request = proof.request(state, &receipt)?;
    if let Some(snapshot) = proof.snapshot.as_deref() {
        let current = request.locked(state, || {
            if proof.database != database(state, id)?
                || !change_snapshot::assignment_current(snapshot, &ManagedSnapshotDomain(state))?
            {
                return Ok(false);
            }
            let observed = request.inspect(state)?;
            Ok(!observed.changes.contains(&true) && !observed.drift.contains(&true))
        })?;
        if !current {
            return Err(invalid());
        }
        if recheck {
            for item in &mut receipt.items {
                if item.state != ItemState::PendingVerification {
                    continue;
                }
                item.state = if item.committed {
                    item.snapshot_id = Some(snapshot.to_owned());
                    receipt.confirmed_net_changed_count += 1;
                    ItemState::Confirmed
                } else {
                    ItemState::Unchanged
                };
                receipt.pending_verification_count -= 1;
            }
            if receipt.confirmed_net_changed_count > 0 {
                receipt.state = ItemState::Confirmed;
                receipt.snapshot_id = Some(snapshot.to_owned());
            } else {
                receipt.state = ItemState::Unchanged;
            }
        }
    }
    if !resolve {
        return Ok(Some(json!(receipt)));
    }
    let ids: Vec<_> = request.operations.iter().map(|cell| &cell.id).collect();
    Ok(Some(
        json!({"receipt":receipt,"ids":ids,"preconfigureOnly":request.preconfigure_only}),
    ))
}
