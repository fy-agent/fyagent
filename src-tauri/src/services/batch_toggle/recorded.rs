//! Signed, single-use assignment previews. The journal knows only digests,
//! item indices and outcomes, never server specs, local paths or prompts.
mod recovery;
use super::{BatchToggleOperation as Cell, Observation};
use crate::{
    app_config::{McpTargetId, SkillTargetId},
    database::Database,
    error::AppError,
    services::{
        change_snapshot::{
            self,
            config_write::proof,
            receipts::{
                self, ItemState, OperationItem, OperationReceipt, OperationResult, Outcome, Stage,
                TargetReceipt, WriteRequest,
            },
        },
        database_restore,
        mcp::bulk_assignment as mcp,
        skill::{self, bulk_assignment as skills},
    },
    store::AppState,
};
pub(crate) use recovery::{
    acknowledge, delivery_id, lookup, pending, pending_mcp_entries, AssignmentTarget, Proof,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use uuid::Uuid;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    pub(crate) operation_id: String,
    pub(crate) target_id: String,
    pub(crate) operations: Vec<Cell>,
    pub(crate) preconfigure_only: bool,
}

fn invalid() -> AppError {
    AppError::InvalidInput("请重新选择要分配的条目".into())
}

impl Request {
    fn skill(&self) -> bool {
        self.target_id == "skill.bulk"
    }

    fn validate(&self) -> Result<(), AppError> {
        let count = self.operations.len();
        let op = Uuid::parse_str(&self.operation_id).map_err(|_| invalid())?;
        if !matches!(count, 1..=512)
            || op.get_version() != Some(uuid::Version::Random)
            || op.get_variant() != uuid::Variant::RFC4122
            || op.to_string() != self.operation_id
            || !matches!(
                self.target_id.as_str(),
                "mcp.bulk" | "skill.bulk" | "mcp.toggle"
            )
            || (self.target_id == "mcp.toggle" && count != 1)
        {
            return Err(invalid());
        }
        let mut seen = HashSet::new();
        for cell in &self.operations {
            let target = if self.skill() {
                cell.target.parse::<SkillTargetId>()?.as_str()
            } else {
                cell.target.parse::<McpTargetId>()?.as_str()
            };
            if target != cell.target
                || cell.id.trim().is_empty()
                || cell.id.len() > 1024
                || !seen.insert((target, &cell.id))
                || cell
                    .expected_identity
                    .as_ref()
                    .is_some_and(|v| !v.is_object())
            {
                return Err(invalid());
            }
        }
        Ok(())
    }

    fn locked<R>(
        &self,
        state: &AppState,
        run: impl FnOnce() -> Result<R, AppError>,
    ) -> Result<R, AppError> {
        let _tx = change_snapshot::transaction_lock()?;
        let _skill = self.skill().then(skill::skill_state_write_guard);
        let _mcp = (!self.skill())
            .then(|| mcp::lock_operations(state, &self.operations))
            .transpose()?;
        let _restore = database_restore::restore_mutex()
            .try_lock()
            .map_err(|_| AppError::Conflict("正在恢复数据".into()))?;
        run()
    }

    fn inspect(&self, state: &AppState) -> Result<Observation, AppError> {
        let mut observed = if self.skill() {
            skills::observe(&state.db, &self.operations, self.preconfigure_only)?
        } else {
            mcp::observe(state, &self.operations, self.preconfigure_only)?
        };
        if observed.changes.len() != self.operations.len()
            || observed.drift.len() != self.operations.len()
        {
            return Err(invalid());
        }
        if self.preconfigure_only {
            super::preferences::observe(&state.db, self.skill(), &self.operations, &mut observed)?;
        }
        Ok(observed)
    }

    fn ticket(
        &self,
        state: &AppState,
        view: &Observation,
        preview_id: String,
    ) -> Result<WriteRequest, AppError> {
        let database = change_snapshot::business_database_identity(&state.db)?;
        let revisions = if self.skill() {
            None
        } else {
            Some(change_snapshot::mcp_revisions(
                &database,
                self.operations.iter().map(|cell| cell.id.as_str()),
            )?)
        };
        let expected_revision = proof((
            "assignment-state/v2",
            database,
            revisions,
            state.db.get_setting(Database::ROUTE_INCARNATION)?,
            view,
        ))?;
        let request_digest = proof((
            "assignment-request/v1",
            self,
            &expected_revision,
            &preview_id,
        ))?;
        Ok(WriteRequest {
            operation_id: self.operation_id.clone(),
            target_id: self.target_id.clone(),
            preview_id,
            request_digest,
            expected_revision,
        })
    }

    pub(crate) fn verify(&self, state: &AppState) -> Result<bool, AppError> {
        self.validate()?;
        self.locked(state, || {
            let view = self.inspect(state)?;
            Ok(!view.drift.contains(&true) && !view.changes.contains(&true))
        })
    }

    fn assignment_target(&self) -> AssignmentTarget<'_> {
        AssignmentTarget::Cells {
            skill: self.skill(),
            cells: &self.operations,
        }
    }

    pub(crate) fn preview(&self, state: &AppState) -> Result<WriteRequest, AppError> {
        self.validate()?;
        self.locked(state, || {
            self.assignment_target().check(&state.db, None)?;
            self.ticket(state, &self.inspect(state)?, Uuid::new_v4().to_string())
        })
    }

    pub(crate) fn execute(
        &self,
        state: &AppState,
        write: &WriteRequest,
    ) -> Result<OperationReceipt, AppError> {
        self.validate()?;
        if write.operation_id != self.operation_id {
            return Err(invalid());
        }
        let input = self
            .operations
            .iter()
            .map(|op| (self.preconfigure_only, op))
            .collect::<Vec<_>>();
        let proof = Proof::new(self, state, write)?;
        receipts::execute_with_proof(write, &self.target_id, &input, Some(proof), |evidence| {
            self.locked(state, || self.commit(state, write, evidence))
                .map_err(|e| {
                    TargetReceipt::from_error(
                        &self.target_id,
                        Stage::PathPolicy,
                        &e,
                        // All post-write failures are resolved inside commit.
                        // Errors propagated here precede the first mutation.
                        Outcome::NotWritten,
                    )
                })
        })
        .map_err(|_| AppError::Conflict("请检查原操作的结果".into()))
    }

    fn commit(
        &self,
        state: &AppState,
        write: &WriteRequest,
        evidence: &mut Option<Proof>,
    ) -> Result<OperationResult, AppError> {
        use ItemState::*;
        let count = self.operations.len();
        // The assignment lease spans reservation, this recheck and publication.
        self.assignment_target()
            .check(&state.db, Some(&self.operation_id))?;
        let before = self.inspect(state)?;
        let fresh = self.ticket(state, &before, write.preview_id.clone())?;
        if fresh.request_digest != write.request_digest
            || fresh.expected_revision != write.expected_revision
            || before.drift.contains(&true)
        {
            // All-or-nothing: no cell was changed if any cell failed review.
            return Ok(OperationResult::uniform(count, Conflict));
        }
        if !before.changes.contains(&true) {
            return Ok(OperationResult::uniform(count, Unchanged));
        }
        change_snapshot::begin_assignment(
            &self.operation_id,
            evidence.as_mut().ok_or_else(invalid)?,
        )?;
        let operation = Some((self.operation_id.as_str(), before.changes.as_slice()));
        let applied = if self.preconfigure_only {
            super::preferences::save(
                &state.db,
                self.skill(),
                &self.operations,
                &before,
                &self.operation_id,
            )
        } else if self.skill() {
            skills::apply_locked(&state.db, &self.operations, &before, operation)
        } else {
            mcp::apply_locked(state, &self.operations, &before.files, operation)
        };
        let snapshot = match applied {
            Ok(id) => id,
            Err(error) => {
                let unchanged = self
                    .inspect(state)
                    .and_then(|v| self.ticket(state, &v, write.preview_id.clone()))
                    .is_ok_and(|current| current.expected_revision == write.expected_revision);
                let status = if !unchanged {
                    PendingVerification
                } else if matches!(error, AppError::Conflict(_)) {
                    Conflict
                } else {
                    Failed
                };
                return Ok(OperationResult::uniform(count, status));
            }
        };
        if let Some(evidence) = evidence {
            evidence.snapshot = snapshot.clone();
        }
        let after = if self.skill() && !self.preconfigure_only {
            skills::observe_after(&state.db, &self.operations, false, &before)
        } else {
            self.inspect(state)
        }
        .ok();
        let mut items = Vec::with_capacity(count);
        for (index, changed) in before.changes.iter().copied().enumerate() {
            let verified = after
                .as_ref()
                .is_some_and(|v| !v.drift[index] && !v.changes[index]);
            let state = if !verified {
                PendingVerification
            } else if changed {
                Confirmed
            } else {
                Unchanged
            };
            items.push(OperationItem {
                index,
                state,
                committed: changed,
                snapshot_id: if state == Confirmed {
                    snapshot.clone()
                } else {
                    None
                },
            });
        }
        let snapshot_id = if items.iter().any(|item| item.state == Confirmed) {
            snapshot
        } else {
            None
        };
        Ok(OperationResult { snapshot_id, items })
    }
}
