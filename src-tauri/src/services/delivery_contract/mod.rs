//! Shared in-process delivery boundary. Only native adapters hold payloads,
//! runtime handles and authority. A renderer never submits evidence.
mod deadline;
pub mod external;
pub mod graph;

use crate::database::dao::delivery::Journal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::num::NonZeroU64;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionKind {
    None,
    WindowFocus,
    SessionRevision,
    DocumentRevision,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TargetVersion {
    pub kind: VersionKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_supported_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    pub can_send: bool,
    pub has_receipt: bool,
    pub can_cancel: bool,
    pub supports_dedup: bool,
    pub target_version: TargetVersion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TargetLock {
    pub instance_id: Uuid,
    pub version_kind: VersionKind,
    pub revision: Option<NonZeroU64>,
    pub adapter_version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Configuration,
    Task,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Action {
    pub project_id: Uuid,
    pub target_lock: TargetLock,
    pub draft_id: Uuid,
    pub draft_revision: NonZeroU64,
    pub grant_digest: [u8; 32],
    pub idempotency_key: Uuid,
    pub kind: ActionKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryError {
    Conflict,
    Revoked,
    Unsupported,
    Unavailable,
    NotFound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Receipt {
    Saved,
    Adopted,
    Delivered,
    Completed,
    Failed,
    OutcomeUnknown,
}

/// No serialization or IPC constructor. Only the trusted adapter can attest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proof {
    StorageReadback(NonZeroU64),
    Loaded(NonZeroU64),
    TargetAccepted,
    TerminalArtifact(Uuid),
    UserConfirmed,
    Rejected,
    Unknown,
}

pub struct Evidence {
    pub action: Action,
    pub proof: Proof,
}

pub struct Inspection {
    pub current: Action,
    pub capabilities: Capabilities,
}

pub struct Prepared {
    action: Action,
    capabilities: Capabilities,
}

impl Prepared {
    pub fn action(&self) -> &Action {
        &self.action
    }
}

/// Implementations must re-check target and grant atomically at the actual
/// mutation boundary. Inspection and preparation never dispatch a request.
pub trait DeliveryAdapter: Clone + Send + 'static {
    fn inspect(&self, action: &Action) -> Result<Inspection, DeliveryError>;
    fn prepare(&self, action: &Action) -> Result<(), DeliveryError>;
    /// Return Unknown for any ambiguity after the dispatch boundary.
    fn deliver(&mut self, action: &Action, deadline: std::time::Instant) -> Evidence;
    /// Read only. Never send, paste, change focus or materialize a new request.
    fn query_receipt(&self, action: &Action) -> Option<Evidence>;
}

impl Action {
    pub(crate) fn fingerprint(&self) -> Result<[u8; 32], DeliveryError> {
        let bytes = serde_json::to_vec(self).map_err(|_| DeliveryError::Unavailable)?;
        Ok(Sha256::digest(bytes).into())
    }

    fn verify(&self, observed: Inspection) -> Result<Capabilities, DeliveryError> {
        if observed.current.grant_digest != self.grant_digest || self.grant_digest == [0; 32] {
            return Err(DeliveryError::Revoked);
        }
        if observed.current != *self
            || self.idempotency_key.is_nil()
            || self.project_id.is_nil()
            || self.draft_id.is_nil()
            || self.target_lock.instance_id.is_nil()
        {
            return Err(DeliveryError::Conflict);
        }
        let caps = observed.capabilities;
        let version = &caps.target_version;
        let adapter = semver::Version::parse(&self.target_lock.adapter_version)
            .map_err(|_| DeliveryError::Unsupported)?;
        if version.kind != self.target_lock.version_kind
            || (version.kind == VersionKind::None) != self.target_lock.revision.is_none()
            || version
                .min_supported_version
                .as_ref()
                .is_some_and(|min| semver::Version::parse(min).map_or(true, |min| adapter < min))
        {
            return Err(DeliveryError::Unsupported);
        }
        Ok(caps)
    }

    fn receipt(
        &self,
        has_receipt: bool,
        evidence: Evidence,
        authority: &dyn ReceiptAuthority,
    ) -> Receipt {
        if evidence.action != *self {
            return Receipt::OutcomeUnknown;
        }
        match (self.kind, evidence.proof) {
            (_, Proof::Rejected) => Receipt::Failed,
            (ActionKind::Configuration, Proof::StorageReadback(r)) if r == self.draft_revision => {
                Receipt::Saved
            }
            (ActionKind::Configuration, Proof::Loaded(r)) if r == self.draft_revision => {
                Receipt::Adopted
            }
            (ActionKind::Task, Proof::TargetAccepted) if has_receipt => Receipt::Delivered,
            (ActionKind::Task, Proof::TerminalArtifact(id))
                if has_receipt
                    && !id.is_nil()
                    && authority.artifact(id).is_some_and(|a| {
                        a.verified
                            && a.artifact.id == id
                            && a.project_id == self.project_id
                            && a.source_action == self.idempotency_key
                            && !a.location_ref.is_nil()
                            && a.content_digest != [0; 32]
                    }) =>
            {
                Receipt::Completed
            }

            _ => Receipt::OutcomeUnknown,
        }
    }
}

/// Resolved from local project and approval state, independently from the
/// sending adapter. History access must not require the old target to be live.
pub trait ReceiptAuthority: Send {
    fn authorize_read(&self, action: &Action) -> Result<(), DeliveryError>;
    fn artifact(&self, id: Uuid) -> Option<graph::Artifact>;
    fn consume_user_confirmation(&mut self, action: &Action) -> bool;
}

pub struct DeliveryService {
    journal: Journal,
    authority: Box<dyn ReceiptAuthority>,
    timeout: std::time::Duration,
}

impl DeliveryService {
    pub fn open(authority: Box<dyn ReceiptAuthority>) -> Result<Self, DeliveryError> {
        Ok(Self {
            journal: Journal::open(&crate::config::get_app_config_dir())?,
            authority,
            timeout: std::time::Duration::from_secs(8),
        })
    }

    pub fn inspect(
        &self,
        adapter: &impl DeliveryAdapter,
        action: &Action,
    ) -> Result<Capabilities, DeliveryError> {
        action.verify(adapter.inspect(action)?)
    }

    pub fn prepare(
        &self,
        adapter: &impl DeliveryAdapter,
        action: &Action,
    ) -> Result<Prepared, DeliveryError> {
        let capabilities = self.inspect(adapter, action)?;
        adapter.prepare(action)?;
        Ok(Prepared {
            action: action.clone(),
            capabilities,
        })
    }

    pub fn deliver(
        &mut self,
        adapter: &mut impl DeliveryAdapter,
        prepared: Prepared,
    ) -> Result<Receipt, DeliveryError> {
        let action = prepared.action;
        let caps = self.inspect(adapter, &action)?;
        if caps != prepared.capabilities {
            return Err(DeliveryError::Conflict);
        }
        if !caps.can_send {
            return Err(DeliveryError::Unsupported);
        }
        if !self.journal.claim(&action, caps.has_receipt)? {
            return self.query_receipt(adapter, &action);
        }
        let mut worker = adapter.clone();
        let command = action.clone();
        let Some(evidence) = deadline::run(self.timeout, move |end| worker.deliver(&command, end))
        else {
            return Ok(Receipt::OutcomeUnknown);
        };
        let receipt = action.receipt(caps.has_receipt, evidence, self.authority.as_ref());
        // A failed local acknowledgement after dispatch must never look retryable.
        Ok(self
            .journal
            .record(&action, receipt)
            .unwrap_or(Receipt::OutcomeUnknown))
    }

    pub fn query_receipt(
        &mut self,
        adapter: &impl DeliveryAdapter,
        action: &Action,
    ) -> Result<Receipt, DeliveryError> {
        self.authority.authorize_read(action)?;
        let current = self.journal.read(action)?.ok_or(DeliveryError::NotFound)?;
        if matches!(
            current,
            Receipt::Adopted | Receipt::Completed | Receipt::Failed
        ) || !self.journal.can_query(action)?
        {
            return Ok(current);
        }
        let worker = adapter.clone();
        let original = action.clone();
        let reply = deadline::run(self.timeout, move |_| worker.query_receipt(&original)).flatten();
        self.authority.authorize_read(action)?;
        match reply {
            Some(evidence) => self.journal.record(
                action,
                action.receipt(true, evidence, self.authority.as_ref()),
            ),
            None => Ok(current),
        }
    }

    pub fn confirm_completion(&mut self, action: &Action) -> Result<Receipt, DeliveryError> {
        self.authority.authorize_read(action)?;
        let current = self.journal.read(action)?.ok_or(DeliveryError::NotFound)?;
        if action.kind != ActionKind::Task {
            return Err(DeliveryError::Unsupported);
        }
        if !matches!(current, Receipt::OutcomeUnknown | Receipt::Delivered) {
            return Ok(current);
        }
        if !self.authority.consume_user_confirmation(action) {
            return Err(DeliveryError::Revoked);
        }
        self.journal.record(action, Receipt::Completed)
    }
}

#[cfg(test)]
mod conformance;
#[cfg(test)]
mod external_tests;
#[cfg(test)]
mod tests;
