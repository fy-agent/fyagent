//! Read-only handoff planning. The host supplies the live project, recipient and
//! verified references on BOTH passes. A draft is neither a send nor a receipt.
use crate::services::{
    delivery_contract::{Capabilities, VersionKind},
    memory_policy::{self as policy, MemoryItem, Scope, UserScope},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use uuid::Uuid;

mod check;
pub(crate) mod host;
#[cfg(test)]
mod tests;

const REVIEW_MS: u64 = 300_000;
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HandoffPacket {
    pub goal: String,
    pub confirmed_decisions: Vec<String>,
    pub open_questions: Vec<String>,
    pub touched_files: Vec<String>,
    pub next_step: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Input {
    pub packet: HandoffPacket,
    pub artifact_ids: BTreeSet<Uuid>,
    pub rule_ids: BTreeSet<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Approval {
    pub context_manifest_digest: String,
    pub grant_generation: u64,
    pub expires_at_ms: u64,
}

// No Deserialize. Resolve these against native state, never against the old session.
#[derive(Serialize)]
pub(crate) struct Billing<'a> {
    pub identity_revision: &'a str,
    pub model: &'a str,
    pub disclosure: &'a str,
}

/// Only current, confirmed artifacts belonging to the active project. No content field.
#[derive(Serialize)]
pub(crate) struct Artifact<'a> {
    pub id: Uuid,
    pub stamp: Uuid,
    pub title: &'a str,
}

pub(crate) struct Live<'a> {
    pub project_id: Uuid,
    pub scope: Uuid,
    pub source_session_ref: Option<Uuid>,
    pub target_seat_ref: Uuid,
    pub target_agent: &'a str,
    pub source_revision: &'a str,
    pub billing: Option<Billing<'a>>,
    pub grant_generation: u64,
    pub memory_revision: Option<Uuid>,
    pub items: &'a [MemoryItem],
    pub floors: &'a policy::Floors,
    pub team: Option<policy::TeamLease<'a>>,
    pub required_rule_ids: &'a BTreeSet<String>,
    pub artifacts: &'a [Artifact<'a>],
    /// Only after #504 has inspected the actual recipient and its version.
    pub native: Option<&'a Capabilities>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Gap {
    Invalid,
    TooLarge,
    Sensitive,
    MissingGoal,
    MissingNextStep,
    MissingRule,
    RuleUnavailable,
    RuleConflict,
    ArtifactUnavailable,
    BillingUnclear,
    Expired,
    Stale,
}
use Gap::*;

#[derive(Serialize)]
pub(crate) struct Rule {
    pub id: String,
    pub scope: &'static str,
    pub text: String,
    pub required: bool,
    pub selected: bool,
}

#[derive(Serialize)]
pub(crate) struct Reference {
    pub id: Uuid,
    pub title: String,
    pub selected: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_packet: Option<HandoffPacket>,
    pub packet: HandoffPacket,
    pub source_session_ref: Option<Uuid>,
    pub target_seat_ref: Uuid,
    pub target_agent: String,
    pub model: Option<String>,
    pub billing_disclosure: Option<String>,
    pub verify_billing: bool,
    pub manual_paste_only: bool,
    pub artifacts: Vec<Reference>,
    pub rules: Vec<Rule>,
    pub gaps: BTreeSet<Gap>,
    pub context_manifest_digest: String,
    pub grant_generation: u64,
    pub expires_at_ms: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Draft {
    pub content: String,
    pub manual_paste_only: bool,
    pub verify_billing: bool,
}

pub(crate) fn preview(input: &Input, live: &Live<'_>, now_ms: u64) -> Result<Preview, Gap> {
    let expires = now_ms.checked_add(REVIEW_MS).ok_or(Invalid)?;
    inspect(input, live, now_ms, expires)
}

/// The host must match the reviewed digest to its local record and consume it
/// once in the same transaction as the target-bound draft write.
pub(crate) fn confirm(
    input: &Input,
    live: &Live<'_>,
    attempt: &Approval,
    now_ms: u64,
) -> Result<Draft, Gap> {
    let expires = attempt.expires_at_ms;
    if expires <= now_ms || expires - now_ms > REVIEW_MS {
        return Err(Expired);
    }
    let current = inspect(input, live, now_ms, expires)?;
    if let Some(gap) = current.gaps.first() {
        return Err(*gap);
    }
    if current.expires_at_ms != expires
        || current.grant_generation != attempt.grant_generation
        || current.context_manifest_digest != attempt.context_manifest_digest
    {
        return Err(Stale);
    }
    Ok(Draft {
        content: check::render(&current)?,
        manual_paste_only: current.manual_paste_only,
        verify_billing: current.verify_billing,
    })
}

fn inspect(
    input: &Input,
    live: &Live<'_>,
    now_ms: u64,
    expires_at_ms: u64,
) -> Result<Preview, Gap> {
    check::input(input, live)?;
    if now_ms < 1000 || expires_at_ms > MAX_SAFE_INTEGER {
        return Err(Invalid);
    }
    let manual_paste_only = !live.native.is_some_and(|c| {
        c.can_send
            && c.has_receipt
            && c.supports_dedup
            && c.target_version.kind == VersionKind::SessionRevision
    });
    let billing = live.billing.as_ref().filter(|b| check::billing(b));
    let mut gaps = BTreeSet::new();
    if !manual_paste_only && billing.is_none() {
        gaps.insert(BillingUnclear);
    }
    if input.packet.goal.trim().is_empty() {
        gaps.insert(MissingGoal);
    }
    if input.packet.next_step.trim().is_empty() {
        gaps.insert(MissingNextStep);
    }
    let mut artifacts = Vec::new();
    let mut ids = BTreeSet::new();
    let mut stamps = Vec::new();
    for item in live.artifacts {
        if item.id.is_nil() || item.stamp.is_nil() || !ids.insert(item.id) {
            return Err(Invalid);
        }
        let selected = input.artifact_ids.contains(&item.id);
        if !check::label(item.title) {
            if selected {
                gaps.insert(Sensitive);
            }
            continue;
        }
        if selected {
            stamps.push((item.id, item.stamp));
        }
        artifacts.push(Reference {
            id: item.id,
            title: item.title.into(),
            selected,
        });
    }
    if !input.artifact_ids.is_subset(&ids) {
        gaps.insert(ArtifactUnavailable);
    }
    // A visible rule is disclosed even if its checkbox has not been ticked.
    // Neither that preview nor its prepared text may outlive the earliest grant.
    let mut expires_at_ms = expires_at_ms;
    if let Some(lease) = &live.team {
        expires_at_ms = expires_at_ms.min(seconds_to_ms(lease.expires_at));
    }
    let mut rules = Vec::new();
    let mut versions = Vec::new();
    if let Err(gap) = select_rules(
        input,
        live,
        (now_ms / 1000) as i64,
        &mut rules,
        &mut versions,
        &mut expires_at_ms,
    ) {
        gaps.insert(gap);
    }
    let mut result = Preview {
        previous_packet: None,
        packet: input.packet.clone(),
        source_session_ref: live.source_session_ref,
        target_seat_ref: live.target_seat_ref,
        target_agent: live.target_agent.into(),
        model: billing.map(|b| b.model.into()),
        billing_disclosure: billing.map(|b| b.disclosure.into()),
        verify_billing: billing.is_none(),
        manual_paste_only,
        artifacts,
        rules,
        gaps,
        context_manifest_digest: String::new(),
        grant_generation: live.grant_generation,
        expires_at_ms,
    };
    if result.gaps.is_empty() {
        check::render(&result)?;
    }
    // The manifest covers the display, all selections and native-only revisions.
    // It has no dispatch authority. A target change always requires a fresh pass.
    let manifest = serde_json::to_vec(&(
        "fyagent.handoff.v1",
        live.project_id,
        live.scope,
        live.source_revision,
        &input.rule_ids,
        &input.artifact_ids,
        &result,
        live.native,
        billing,
        live.memory_revision,
        live.required_rule_ids,
        live.team
            .as_ref()
            .map(|lease| (lease.team_id, lease.expires_at)),
        versions,
        stamps,
    ))
    .map_err(|_| Invalid)?;
    result.context_manifest_digest = format!("{:x}", Sha256::digest(manifest));
    Ok(result)
}

fn seconds_to_ms(seconds: i64) -> u64 {
    u64::try_from(seconds)
        .unwrap_or_default()
        .saturating_mul(1000)
}

fn select_rules(
    input: &Input,
    live: &Live<'_>,
    now: i64,
    rules: &mut Vec<Rule>,
    versions: &mut Vec<[u8; 32]>,
    expires: &mut u64,
) -> Result<(), Gap> {
    let project = live.project_id.to_string();
    let empty = BTreeSet::new();
    let context = policy::Context {
        project_id: Some(&project),
        agent: live.target_agent,
        now,
        excluded: &empty,
        prefer_project: &empty,
        team: live.team.as_ref().map(|t| policy::TeamLease {
            team_id: t.team_id,
            expires_at: t.expires_at,
            rules: t.rules,
        }),
    };
    let visible = policy::inspect(live.items, live.floors, &context)
        .map_err(policy_gap)?
        .visible;
    let mut excluded = BTreeSet::new();
    let mut required = live.required_rule_ids.clone();
    let mut blocked = false;
    for item in visible {
        let scope = match item.scope {
            Scope::User(UserScope::Project { .. }) => "project",
            Scope::User(UserScope::Personal { .. }) => "personal",
            Scope::TeamReadOnly {
                required: mandatory,
                ..
            } => {
                if mandatory {
                    required.insert(item.id.clone());
                }
                "team"
            }
        };
        let selected = input.rule_ids.contains(&item.id);
        let required = required.contains(&item.id);
        if !selected {
            excluded.insert(item.id.clone());
        }
        if !check::id(&item.id) || !check::portable(&item.text) {
            blocked |= required || selected;
            continue;
        }
        if let policy::Expiry::Until(end) = item.expiry {
            *expires = (*expires).min(seconds_to_ms(end));
        }
        if selected {
            // A lease, scope or provenance can change without changing the rendered words.
            let binding = serde_json::to_vec(item).map_err(|_| Invalid)?;
            versions.push(Sha256::digest(binding).into());
        }
        rules.push(Rule {
            id: item.id.clone(),
            text: item.text.clone(),
            scope,
            required,
            selected,
        });
    }
    if blocked {
        return Err(Sensitive);
    }
    if !required.is_subset(&input.rule_ids) {
        return Err(MissingRule);
    }
    if versions.len() != input.rule_ids.len() {
        return Err(RuleUnavailable);
    }
    let chosen = policy::inspect(
        live.items,
        live.floors,
        &policy::Context {
            excluded: &excluded,
            ..context
        },
    )
    .map_err(policy_gap)?;
    let allowed = chosen.selected().map_err(policy_gap)?;
    if allowed.len() != input.rule_ids.len()
        || allowed
            .iter()
            .any(|rule| !input.rule_ids.contains(&rule.id))
    {
        return Err(RuleUnavailable);
    }
    Ok(())
}

fn policy_gap(error: policy::PolicyError) -> Gap {
    match error {
        policy::PolicyError::LeaseExpired => Expired,
        policy::PolicyError::Required => MissingRule,
        policy::PolicyError::Conflict => RuleConflict,
        _ => RuleUnavailable,
    }
}
