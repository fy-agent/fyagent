//! Only immutable references cross a session boundary. Native stores resolve
//! each one again in the receiving project at use time.
use super::DeliveryError;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RevisionRef {
    pub id: Uuid,
    pub revision: NonZeroU64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Project {
    pub project: RevisionRef,
    pub directories: Vec<Uuid>,
    pub archived: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Session {
    pub session_id: Uuid,
    /// Legacy sessions stay unassigned until an explicit user decision.
    pub project_id: Option<Uuid>,
    pub instance_id: Uuid,
    pub external_session_ref: Uuid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Artifact {
    pub artifact: RevisionRef,
    pub project_id: Uuid,
    pub source_action: Uuid,
    pub location_ref: Uuid,
    pub content_digest: [u8; 32],
    pub verified: bool,
}

// Distinct reference types prevent implicit promotion of a capture to memory,
// or turning a reference into a credential or an execution grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Persona(pub RevisionRef);
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capture(pub RevisionRef);
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryItem(pub RevisionRef);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capability(pub RevisionRef);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CredentialRef(pub RevisionRef);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "reference",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum ContextItem {
    Persona(Persona),
    Memory(MemoryItem),
    Artifact(RevisionRef),
    ProjectRule(RevisionRef),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContextManifest {
    pub project: RevisionRef,
    pub source_session_id: Uuid,
    pub items: Vec<ContextItem>,
}

pub trait ContextAuthority {
    fn project(&self, id: Uuid) -> Option<Project>;
    fn session(&self, id: Uuid) -> Option<Session>;
    /// Resolve the exact type, project, revision, approval and current access.
    /// A missing, revoked, unreviewed or forgotten reference must return false.
    fn can_read(&self, target: Session, item: ContextItem) -> bool;
}

impl ContextManifest {
    pub fn for_session(
        &self,
        authority: &impl ContextAuthority,
        target_id: Uuid,
    ) -> Result<Self, DeliveryError> {
        let project = authority
            .project(self.project.id)
            .ok_or(DeliveryError::Revoked)?;
        let source = authority
            .session(self.source_session_id)
            .ok_or(DeliveryError::Revoked)?;
        let target = authority.session(target_id).ok_or(DeliveryError::Revoked)?;
        if project.archived
            || self.project.id.is_nil()
            || project.project != self.project
            || source.session_id != self.source_session_id
            || target.session_id != target_id
            || source.project_id != Some(self.project.id)
            || target.project_id != source.project_id
            || self.items.iter().any(|item| {
                !authority.can_read(source, *item) || !authority.can_read(target, *item)
            })
        {
            return Err(DeliveryError::Revoked);
        }
        Ok(Self {
            source_session_id: target_id,
            ..self.clone()
        })
    }
}
