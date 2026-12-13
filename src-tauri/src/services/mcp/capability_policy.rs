//! Exact native permissions. Serde records belong in protected host storage, never IPC.
//! The caller verifies confirmations, reloads the current policy and inventory, and
//! serializes authorization changes with the final check and dispatch.

use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Binding {
    pub project_id: String,
    pub seat_id: String,
    pub app_id: String,
    pub source_id: String,
    /// Native identity including the full transport configuration.
    pub source_digest: String,
}

/// No ordering or inheritance. Issue one record per selected tool and operation.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum Operation {
    Connect,
    LoadSchema(String),
    Execute(String),
}

impl Operation {
    fn tool(&self) -> Option<&str> {
        match self {
            Self::Connect => None,
            Self::LoadSchema(id) | Self::Execute(id) => Some(id),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CapabilityLock {
    pub version: String,
    pub artifact_hash: String,
    pub schema_hash: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum Kind {
    Mcp,
    Skill { scripts: bool, nested: bool },
}

/// Native classification under actual runtime restrictions, never publisher hints.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Effects {
    pub untrusted_input: bool,
    pub sensitive_read: bool,
    pub disk_write: bool,
    pub network_send: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Facts {
    pub kind: Kind,
    pub lock: CapabilityLock,
    pub effects: Effects,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Snapshot {
    pub binding: Binding,
    pub operation: Operation,
    /// Only Connect can precede a complete, classified catalogue.
    pub facts: Option<Facts>,
    pub policy_revision: u64,
    /// Host-owned epoch. Advance on revocation or drift before accepting another request.
    pub generation: u64,
    pub expires_at: i64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CapabilityGrant {
    approved: Snapshot,
    confirmation: String,
    risk_confirmation: Option<String>,
}

impl CapabilityGrant {
    pub(crate) fn snapshot(&self) -> &Snapshot {
        &self.approved
    }
}

/// References to separate, already verified native confirmation events.
#[derive(Clone, Copy)]
pub(crate) struct Confirmation<'a> {
    pub id: &'a str,
    pub reviewed: &'a Snapshot,
}

pub(crate) enum Ban<'a> {
    All,
    App(&'a str),
    Source(&'a str),
    Tool {
        source_id: &'a str,
        tool_id: &'a str,
    },
}

impl Ban<'_> {
    fn valid(&self) -> bool {
        match self {
            Self::All => true,
            Self::App(app) => id(app),
            Self::Source(source) => id(source),
            Self::Tool { source_id, tool_id } => id(source_id) && id(tool_id),
        }
    }

    fn blocks(&self, s: &Snapshot) -> bool {
        match self {
            Self::All => true,
            Self::App(app) => s.binding.app_id == *app,
            Self::Source(source) => s.binding.source_id == *source,
            Self::Tool { source_id, tool_id } => {
                s.binding.source_id == *source_id && s.operation.tool() == Some(*tool_id)
            }
        }
    }
}

/// Effective capabilities from all applications, including approved untrusted
/// inputs. Missing classification on an active entry is not a read-only grant.
pub(crate) struct Exposure<'a> {
    pub binding: &'a Binding,
    pub effects: Option<Effects>,
    pub expires_at: i64,
    pub revoked: bool,
}

/// Fresh native observation for this action, never reconstructed from a grant.
/// Times are Unix milliseconds. None means the corresponding list is unknown.
pub(crate) struct Live<'a> {
    pub current: &'a Snapshot,
    pub now: i64,
    pub revoked: bool,
    pub isolated: bool,
    pub bans: Option<&'a [Ban<'a>]>,
    pub active: Option<&'a [Exposure<'a>]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Drift {
    pub source: bool,
    pub version: bool,
    pub artifact: bool,
    pub schema: bool,
    pub risk: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Denied {
    TeamBan,
    Unapproved,
    Unverified,
    IsolationUnavailable,
    WrongScope,
    Expired,
    Revoked,
    PolicyChanged,
    Drift(Drift),
    RiskReviewRequired,
    ToxicCombination,
}

fn id(s: &str) -> bool {
    !s.is_empty() && s.trim() == s && !s.contains('*') && !s.chars().any(char::is_control)
}

fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Binding {
    fn valid(&self) -> bool {
        [
            &self.project_id,
            &self.seat_id,
            &self.app_id,
            &self.source_id,
        ]
        .into_iter()
        .all(|s| id(s))
            && digest(&self.source_digest)
    }
}

impl Snapshot {
    fn valid(&self) -> bool {
        if !self.binding.valid() || self.policy_revision == 0 || self.generation == 0 {
            return false;
        }
        match (self.operation.tool(), &self.facts) {
            (None, None) => true,
            (Some(tool), Some(facts)) => {
                // Match the names admitted by capability_list::collect.
                let tool_ok = match facts.kind {
                    Kind::Mcp => {
                        !tool.is_empty()
                            && tool.len() <= 128
                            && tool.bytes().all(|b| {
                                b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-')
                            })
                    }
                    Kind::Skill { .. } => id(tool),
                };
                tool_ok
                    && id(&facts.lock.version)
                    && digest(&facts.lock.artifact_hash)
                    && digest(&facts.lock.schema_hash)
            }
            _ => false,
        }
    }

    fn requires_second_review(&self) -> bool {
        let kind = self.facts.as_ref().map(|f| f.kind);
        matches!(kind, Some(Kind::Skill { scripts, nested }) if scripts || nested)
    }

    fn compare(&self, current: &Self) -> Result<(), Denied> {
        let (a, b) = (&self.binding, &current.binding);
        if a.project_id != b.project_id
            || a.seat_id != b.seat_id
            || a.app_id != b.app_id
            || a.source_id != b.source_id
            || self.operation != current.operation
            || self.expires_at != current.expires_at
        {
            return Err(Denied::WrongScope);
        }
        if self.generation != current.generation {
            return Err(Denied::Revoked);
        }
        if self.policy_revision != current.policy_revision {
            return Err(Denied::PolicyChanged);
        }
        let old = self.facts.as_ref();
        let new = current.facts.as_ref();
        if a.source_digest != b.source_digest || old != new {
            return Err(Denied::Drift(Drift {
                source: a.source_digest != b.source_digest,
                version: old.map(|f| &f.lock.version) != new.map(|f| &f.lock.version),
                artifact: old.map(|f| &f.lock.artifact_hash) != new.map(|f| &f.lock.artifact_hash),
                schema: old.map(|f| &f.lock.schema_hash) != new.map(|f| &f.lock.schema_hash),
                risk: old.map(|f| (f.kind, f.effects)) != new.map(|f| (f.kind, f.effects)),
            }));
        }
        Ok(())
    }
}

fn combination(live: &Live<'_>) -> Result<(), Denied> {
    let requested = &live.current.binding;
    // Only a source-only Connect can reach this point without classified facts.
    let mut effects = live
        .current
        .facts
        .as_ref()
        .map(|facts| facts.effects)
        .unwrap_or(Effects {
            untrusted_input: false,
            sensitive_read: false,
            disk_write: false,
            network_send: false,
        });
    for exposure in live.active.ok_or(Denied::Unverified)? {
        let b = exposure.binding;
        if exposure.revoked || (1..=live.now).contains(&exposure.expires_at) {
            continue;
        }
        if !id(&b.project_id) || !id(&b.seat_id) {
            return Err(Denied::Unverified);
        }
        if b.project_id != requested.project_id || b.seat_id != requested.seat_id {
            continue;
        }
        if !b.valid() || exposure.expires_at <= 0 {
            return Err(Denied::Unverified);
        }
        let e = exposure.effects.ok_or(Denied::Unverified)?;
        effects.untrusted_input |= e.untrusted_input;
        effects.sensitive_read |= e.sensitive_read;
        effects.disk_write |= e.disk_write;
        effects.network_send |= e.network_send;
    }
    if effects.untrusted_input
        && effects.sensitive_read
        && (effects.disk_write || effects.network_send)
    {
        return Err(Denied::ToxicCombination);
    }
    Ok(())
}

fn evaluate(reviewed: Option<&Snapshot>, live: &Live<'_>) -> Result<(), Denied> {
    let current = live.current;
    let bans = live.bans.ok_or(Denied::Unverified)?;
    if bans.iter().any(|b| b.blocks(current)) {
        return Err(Denied::TeamBan);
    }
    if bans.iter().any(|b| !b.valid()) {
        return Err(Denied::Unverified);
    }
    if !live.isolated {
        return Err(Denied::IsolationUnavailable);
    }
    let approved = reviewed.ok_or(Denied::Unapproved)?;
    if live.revoked {
        return Err(Denied::Revoked);
    }
    if live.now <= 0 || !approved.valid() || !current.valid() {
        return Err(Denied::Unverified);
    }
    if approved.expires_at <= live.now || current.expires_at <= live.now {
        return Err(Denied::Expired);
    }
    approved.compare(current)?;
    combination(live)
}

/// Check visibility of a description without creating any permission.
pub(crate) fn can_preview_schema(live: &Live<'_>) -> bool {
    matches!(live.current.operation, Operation::LoadSchema(_))
        && evaluate(Some(live.current), live).is_ok()
}

pub(crate) fn approve(
    first: Option<Confirmation<'_>>,
    second: Option<Confirmation<'_>>,
    live: &Live<'_>,
) -> Result<CapabilityGrant, Denied> {
    evaluate(first.map(|c| c.reviewed), live)?;
    let first = first.filter(|c| id(c.id)).ok_or(Denied::Unapproved)?;
    let risk_confirmation = if first.reviewed.requires_second_review() {
        let second = second
            .filter(|c| id(c.id) && c.id != first.id && c.reviewed == first.reviewed)
            .ok_or(Denied::RiskReviewRequired)?;
        Some(second.id.to_string())
    } else {
        None
    };
    Ok(CapabilityGrant {
        approved: first.reviewed.clone(),
        confirmation: first.id.to_string(),
        risk_confirmation,
    })
}

/// Recheck immediately before the exact operation. Never cache a positive result.
pub(crate) fn check(grant: Option<&CapabilityGrant>, live: &Live<'_>) -> Result<(), Denied> {
    evaluate(grant.map(CapabilityGrant::snapshot), live)?;
    let grant = grant
        .filter(|g| id(&g.confirmation))
        .ok_or(Denied::Unapproved)?;
    if grant.approved.requires_second_review()
        && !grant
            .risk_confirmation
            .as_deref()
            .is_some_and(|s| id(s) && s != grant.confirmation)
    {
        return Err(Denied::RiskReviewRequired);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
