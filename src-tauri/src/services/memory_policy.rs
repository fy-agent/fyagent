//! Pure policy for native memory records. Serde is for trusted storage only, never IPC.
//! The caller owns identity, source verification, protected floors, clock, scanning,
//! and rechecking the entire selected manifest immediately before delivery.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PolicyError {
    Invalid,
    Stale,
    ReadOnly,
    Required,
    LeaseExpired,
    Conflict,
}

use PolicyError::{Invalid, Stale};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum Origin {
    Manual,
    Import,
    Conversation,
    Repository,
    TeamPublication,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Provenance {
    pub origin: Origin,
    pub locator: String,
    pub captured_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum Confidence {
    UserConfirmed,
    ModelInferred,
    Unknown,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Capture {
    pub id: String,
    pub revision: u64,
    pub text: String,
    pub source: Provenance,
    pub confidence: Confidence,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum Expiry {
    Manual,
    Until(i64),
}

impl Expiry {
    fn expired(self, now: i64) -> bool {
        matches!(self, Self::Until(end) if now >= end)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum UserScope {
    Project {
        project_id: String,
        allowed_agents: BTreeSet<String>,
    },
    Personal {
        allowed_agents: BTreeSet<String>,
    },
}

impl UserScope {
    fn agents(&self) -> &BTreeSet<String> {
        match self {
            Self::Project { allowed_agents, .. } | Self::Personal { allowed_agents } => {
                allowed_agents
            }
        }
    }

    fn project(&self) -> Option<&str> {
        match self {
            Self::Project { project_id, .. } => Some(project_id),
            Self::Personal { .. } => None,
        }
    }

    fn valid(&self) -> bool {
        self.project().is_none_or(valid_id) && self.agents().iter().all(|a| valid_id(a))
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum Scope {
    User(UserScope),
    TeamReadOnly { team_id: String, required: bool },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MemoryItem {
    pub id: String,
    pub revision: u64,
    pub text: String,
    pub source: Provenance,
    pub confidence: Confidence,
    pub scope: Scope,
    pub expiry: Expiry,
    pub rule_key: Option<String>,
    pub paused: bool,
}

/// Explicit user decision, constructed by the native review owner.
pub(crate) struct Review {
    pub text: String,
    pub scope: UserScope,
    pub expiry: Expiry,
    pub rule_key: Option<String>,
}

fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.trim() == value && !value.chars().any(char::is_control)
}

impl Provenance {
    fn valid(&self, now: i64) -> bool {
        valid_id(&self.locator) && (1..=now).contains(&self.captured_at)
    }
}

impl Capture {
    pub(crate) fn review_due(&self, now: i64) -> bool {
        now.saturating_sub(self.source.captured_at) >= 30 * 86400
    }

    /// Validate before admitting a draft or displaying one from a restored snapshot.
    pub(crate) fn validate(&self, now: i64, floors: &Floors) -> Result<(), PolicyError> {
        if floors.entries.contains_key(&self.id) {
            return Err(Stale);
        }
        if !valid_id(&self.id)
            || self.revision == 0
            || self.text.trim().is_empty()
            || self.source.origin == Origin::TeamPublication
            || !self.source.valid(now)
        {
            return Err(Invalid);
        }
        Ok(())
    }

    pub(crate) fn confirm(
        &self,
        expected_revision: u64,
        review: Review,
        now: i64,
        floors: &Floors,
    ) -> Result<MemoryItem, PolicyError> {
        if self.revision != expected_revision {
            return Err(Stale);
        }
        self.validate(now, floors)?;
        if review.scope.agents().is_empty() || review.expiry.expired(now) {
            return Err(Invalid);
        }
        let item = MemoryItem {
            id: self.id.clone(),
            revision: self.revision.checked_add(1).ok_or(Invalid)?,
            text: review.text,
            source: self.source.clone(),
            confidence: Confidence::UserConfirmed,
            scope: Scope::User(review.scope),
            expiry: review.expiry,
            rule_key: review.rule_key,
            paused: false,
        };
        item.validate(now)?;
        Ok(item)
    }
}

impl MemoryItem {
    fn validate(&self, now: i64) -> Result<(), PolicyError> {
        let valid_scope = match &self.scope {
            Scope::User(scope) => {
                scope.valid()
                    && self.source.origin != Origin::TeamPublication
                    && self.confidence == Confidence::UserConfirmed
            }
            Scope::TeamReadOnly { team_id, .. } => {
                valid_id(team_id) && self.source.origin == Origin::TeamPublication
            }
        };
        if !valid_scope
            || !valid_id(&self.id)
            || self.revision == 0
            || self.text.trim().is_empty()
            || !self.source.valid(now)
            || !self.rule_key.as_deref().is_none_or(valid_id)
        {
            return Err(Invalid);
        }
        Ok(())
    }
}

/// Complete publication for this execution, supplied only after native lease and
/// publisher verification. An invalid lease must not be converted into None.
pub(crate) struct TeamLease<'a> {
    pub team_id: &'a str,
    pub expires_at: i64,
    pub rules: &'a [MemoryItem],
}

pub(crate) struct Context<'a> {
    pub project_id: Option<&'a str>,
    pub agent: &'a str,
    pub now: i64,
    pub excluded: &'a BTreeSet<String>,
    pub prefer_project: &'a BTreeSet<String>,
    pub team: Option<TeamLease<'a>>,
}

pub(crate) struct Inspection<'a> {
    pub visible: Vec<&'a MemoryItem>,
    pub conflicts: BTreeSet<&'a str>,
    selected: Option<Vec<&'a MemoryItem>>,
}

impl<'a> Inspection<'a> {
    /// Candidates for native secret scanning and manifest comparison, not a send permit.
    pub(crate) fn selected(&self) -> Result<&[&'a MemoryItem], PolicyError> {
        self.selected.as_deref().ok_or(PolicyError::Conflict)
    }
}

pub(crate) fn inspect<'a>(
    items: &'a [MemoryItem],
    floors: &Floors,
    context: &Context<'a>,
) -> Result<Inspection<'a>, PolicyError> {
    if !valid_id(context.agent) || !context.project_id.is_none_or(valid_id) || context.now <= 0 {
        return Err(Invalid);
    }
    let mut visible = Vec::new();
    let mut ids = BTreeSet::new();
    for item in items {
        let Scope::User(scope) = &item.scope else {
            return Err(PolicyError::ReadOnly);
        };
        if !ids.insert(item.id.as_str()) {
            return Err(Invalid);
        }
        if !floors.permits(item)
            || item.paused
            || item.expiry.expired(context.now)
            || !scope.agents().contains(context.agent)
            || scope
                .project()
                .is_some_and(|p| Some(p) != context.project_id)
        {
            continue;
        }
        item.validate(context.now)?;
        visible.push(item);
    }
    if let Some(lease) = &context.team {
        if lease.expires_at <= context.now {
            return Err(PolicyError::LeaseExpired);
        }
        if !valid_id(lease.team_id) {
            return Err(Invalid);
        }
        for item in lease.rules {
            let Scope::TeamReadOnly { team_id, required } = &item.scope else {
                return Err(Invalid);
            };
            if team_id != lease.team_id
                || floors.entries.contains_key(&item.id)
                || !ids.insert(item.id.as_str())
            {
                return Err(Invalid);
            }
            item.validate(context.now)?;
            if item.paused || item.expiry.expired(context.now) {
                if *required {
                    return Err(PolicyError::Required);
                }
                continue;
            }
            if *required && context.excluded.contains(&item.id) {
                return Err(PolicyError::Required);
            }
            visible.push(item);
        }
    }
    let mut candidates: Vec<_> = visible
        .iter()
        .copied()
        .filter(|item| !context.excluded.contains(&item.id))
        .collect();
    if visible.len() - candidates.len() != context.excluded.len() {
        return Err(Stale);
    }
    // Keys are explicit native rule identities. Never infer a conflict from prose.
    let mut project = BTreeMap::new();
    for item in &candidates {
        if let (Scope::User(UserScope::Project { .. }), Some(key)) = (&item.scope, &item.rule_key) {
            project.insert(key, &item.text);
        }
    }
    let mut resolved = BTreeSet::new();
    candidates.retain(|item| {
        if let (Scope::User(UserScope::Personal { .. }), Some(key)) = (&item.scope, &item.rule_key)
        {
            if context.prefer_project.contains(key)
                && project.get(key).is_some_and(|text| **text != item.text)
            {
                resolved.insert(key);
                return false;
            }
        }
        true
    });
    if resolved.len() != context.prefer_project.len() {
        return Err(Stale);
    }
    let conflicts = conflicting_keys(candidates.iter().copied());
    let selected = conflicts.is_empty().then_some(candidates);
    Ok(Inspection {
        visible,
        conflicts,
        selected,
    })
}

/// Use the same explicit conflict identities for final sends and for checking
/// whether a subset of mandatory rules can be used together.
pub(super) fn conflicting_keys<'a>(
    candidates: impl IntoIterator<Item = &'a MemoryItem>,
) -> BTreeSet<&'a str> {
    let mut seen = BTreeMap::new();
    let mut conflicts = BTreeSet::new();
    for item in candidates {
        if let Some(key) = item.rule_key.as_deref() {
            if seen
                .insert(key, &item.text)
                .is_some_and(|old| old != &item.text)
            {
                conflicts.insert(key);
            }
        }
    }
    conflicts
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bound {
    revision: u64,
    // None means permanent withdrawal. A larger snapshot version cannot revive it.
    retained: Option<UserScope>,
}

/// Stored separately from restorable memory rows. Missing authority is an error
/// at the storage boundary. Only a new, empty ledger may use Default.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Floors {
    entries: BTreeMap<String, Bound>,
}

impl Floors {
    /// Checks the protected revision floor only. Scope, expiry and lease still require inspect.
    pub(crate) fn permits(&self, item: &MemoryItem) -> bool {
        let Some(bound) = self.entries.get(&item.id) else {
            return true;
        };
        let Scope::User(scope) = &item.scope else {
            return false;
        };
        bound.revision > 0
            && item.revision >= bound.revision
            && bound.retained.as_ref() == Some(scope)
    }
}

pub(crate) enum Action {
    Withdraw,
    Narrow(BTreeSet<String>),
}

pub(crate) struct Change {
    pub retained: Option<MemoryItem>,
    pub job: ForgetJob,
}

/// Apply to a transaction-local ledger and commit the floor, retained row (or
/// deletion), and job atomically, before attempting any external cleanup.
pub(crate) fn revoke(
    item: &MemoryItem,
    expected_revision: u64,
    floors: &mut Floors,
    action: Action,
) -> Result<Change, PolicyError> {
    let Scope::User(scope) = &item.scope else {
        return Err(PolicyError::ReadOnly);
    };
    if item.revision != expected_revision || !floors.permits(item) {
        return Err(Stale);
    }
    if item.revision == 0 || !valid_id(&item.id) {
        return Err(Invalid);
    }
    let generation = item.revision.checked_add(1).ok_or(Invalid)?;
    let (retained, delta) = match action {
        Action::Withdraw => (None, Delta::All),
        Action::Narrow(agents) => {
            if !scope.valid() || !agents.is_subset(scope.agents()) || &agents == scope.agents() {
                return Err(Invalid);
            }
            let removed = scope.agents().difference(&agents).cloned().collect();
            let narrower = match scope {
                UserScope::Project { project_id, .. } => UserScope::Project {
                    project_id: project_id.clone(),
                    allowed_agents: agents,
                },
                UserScope::Personal { .. } => UserScope::Personal {
                    allowed_agents: agents,
                },
            };
            (Some(narrower), Delta::Agents(removed))
        }
    };
    floors.entries.insert(
        item.id.clone(),
        Bound {
            revision: generation,
            retained: retained.clone(),
        },
    );
    Ok(Change {
        retained: retained.map(|scope| MemoryItem {
            revision: generation,
            scope: Scope::User(scope),
            ..item.clone()
        }),
        job: ForgetJob {
            item_id: item.id.clone(),
            generation: Generation {
                revision: generation,
                restore: 0,
            },
            delta,
            receipts: Vec::new(),
            enumerated: false,
        },
    })
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum Target {
    Index(String),
    Cache(String),
    ManagedBlock { agent: String, id: String },
    Projection { agent: String, id: String },
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum Observation {
    Offline,
    Failed,
    Present,
    Absent,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Delta {
    All,
    Agents(BTreeSet<String>),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Receipt {
    pub target: Target,
    pub observation: Option<Observation>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Generation {
    pub revision: u64,
    pub restore: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ForgetJob {
    pub item_id: String,
    pub generation: Generation,
    delta: Delta,
    enumerated: bool,
    receipts: Vec<Receipt>,
}

impl ForgetJob {
    pub(crate) fn pause_projections(
        item: &MemoryItem,
        targets: &BTreeSet<Target>,
    ) -> Result<Self, PolicyError> {
        if !item.paused
            || !matches!(item.scope, Scope::User(_))
            || targets
                .iter()
                .any(|t| !matches!(t, Target::ManagedBlock { .. }))
        {
            return Err(Invalid);
        }
        let mut job = Self {
            item_id: item.id.clone(),
            generation: Generation {
                revision: item.revision,
                restore: 0,
            },
            delta: Delta::All,
            receipts: Vec::new(),
            enumerated: false,
        };
        job.discover(targets)?;
        Ok(job)
    }

    /// On snapshot restore, old absence proofs are no longer authoritative.
    /// Keep known targets even if a restored binding inventory omits them.
    pub(crate) fn recheck_after_restore(&mut self) -> Result<(), PolicyError> {
        self.enumerated = false;
        self.generation.restore = self.generation.restore.checked_add(1).ok_or(Invalid)?;
        for receipt in &mut self.receipts {
            receipt.observation = None;
        }
        Ok(())
    }

    /// The entire native inventory for this item, including disconnected bindings.
    /// Retry discovery must never silently drop a previous offline target.
    pub(crate) fn discover(&mut self, inventory: &BTreeSet<Target>) -> Result<(), PolicyError> {
        self.enumerated = false;
        let known: BTreeSet<_> = self.receipts.iter().map(|r| &r.target).collect();
        let mut pending = Vec::new();
        for t in inventory {
            let (id, owner) = match t {
                Target::Index(id) | Target::Cache(id) => (id, None),
                Target::ManagedBlock { agent, id } | Target::Projection { agent, id } => {
                    (id, Some(agent))
                }
            };
            if !valid_id(id) || owner.is_some_and(|a| !valid_id(a)) {
                return Err(Invalid);
            }
            if let Delta::Agents(removed) = &self.delta {
                if !owner.is_some_and(|a| removed.contains(a)) {
                    continue;
                }
            }
            if !known.contains(t) {
                pending.push(Receipt {
                    target: t.clone(),
                    observation: None,
                });
            }
        }
        self.receipts.extend(pending);
        self.enumerated = true;
        Ok(())
    }

    pub(crate) fn receipts(&self) -> &[Receipt] {
        &self.receipts
    }

    /// Only native, ownership-checked readback can report Absent.
    pub(crate) fn record(
        &mut self,
        item_id: &str,
        generation: Generation,
        target: &Target,
        observed: Observation,
    ) -> Result<(), PolicyError> {
        if !self.enumerated || item_id != self.item_id || generation != self.generation {
            return Err(Stale);
        }
        let receipt = self
            .receipts
            .iter_mut()
            .find(|r| &r.target == target)
            .ok_or(Invalid)?;
        receipt.observation = Some(observed);
        Ok(())
    }

    pub(crate) fn complete(&self) -> bool {
        self.enumerated
            && self
                .receipts
                .iter()
                .all(|r| r.observation == Some(Observation::Absent))
    }
}

#[cfg(test)]
mod tests;
