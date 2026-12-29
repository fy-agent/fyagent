//! Personal-only authoring. A preview is owned plain text, never an execution or
//! a permission. The host binds it to the native run and verifies every reference.
use super::privacy::sensitive;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

mod draft;
mod experience;
pub(crate) mod host;
mod share;
mod template;
#[cfg(test)]
mod tests;

const WINDOW_MS: u64 = 7 * 24 * 60 * 60 * 1000;
const MAX_BYTES: usize = 65_536;
// JSON escaping can double UTF-8 text and the package also carries input names.
pub(crate) const MAX_PACKAGE_BYTES: usize = 3 * MAX_BYTES;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error {
    Invalid,
    Stale,
    Unsafe,
    TooLong,
}
use Error::*;
type Result<T> = std::result::Result<T, Error>;

#[derive(Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Change {
    Save {
        id: Uuid,
        expected_revision: u32,
        content: Content,
    },
    BindContext {
        id: Uuid,
        expected_revision: u32,
        bindings: Vec<ContextRef>,
    },
    Rollback {
        id: Uuid,
        expected_revision: u32,
        target_revision: u32,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Content {
    Method {
        title: String,
        inputs: Vec<String>,
        steps: Vec<String>,
        checklist: Vec<String>,
        context_refs: Vec<Uuid>,
        capability_lock_refs: Vec<Uuid>,
    },
    Instruction {
        title: String,
        inputs: Vec<String>,
        template: String,
        shortcut_tag: Option<String>,
    },
}

/// Keep only which categories need explicit replacement. Never revive old IDs.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Needs {
    context: bool,
    capabilities: bool,
}

impl Needs {
    fn any(self) -> bool {
        self.context || self.capabilities
    }
    fn satisfied(self, content: &Content) -> bool {
        let (context, locks) = content.references();
        (!self.context || !context.is_empty()) && (!self.capabilities || !locks.is_empty())
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ContextRef {
    id: Uuid,
    version: u64,
}

// Stored only inside a personal encrypted revision, never in a share package.
// A context change creates another version, without granting any tools.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalBinding {
    project: Uuid,
    route: Uuid,
    items: Vec<ContextRef>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    binding: Option<LocalBinding>,
    #[serde(deserialize_with = "template::read_content")]
    content: Content,
    created_at_ms: u64,
    restored_from: Option<u32>,
    needs: Needs,
}

impl Revision {
    fn portable_needs(&self) -> Needs {
        let (context, locks) = self.content.references();
        Needs {
            context: self.needs.context || !context.is_empty(),
            capabilities: self.needs.capabilities || !locks.is_empty(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    id: Uuid,
    revision: u32,
    at_ms: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Book {
    items: BTreeMap<Uuid, Vec<Revision>>,
    // Indexed across all methods and instructions to prevent counting a receipt twice.
    completed: BTreeMap<Uuid, Event>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    pub id: Uuid,
    pub revision: u32,
    pub text: String,
    pub sample: bool,
    pub requires_rebind: bool,
    #[serde(skip)]
    pub context_refs: Vec<Uuid>,
    #[serde(skip)]
    pub capability_lock_refs: Vec<Uuid>,
}

impl Book {
    // A suggestion creates an independent project-only check. Personal books
    // may contain tools, private context or unrelated methods with the same
    // title. None of those bindings is inherited by an automatic request.
    pub(super) fn reviewed_check(&self, id: &str) -> bool {
        let Ok(id) = Uuid::parse_str(id) else {
            return false;
        };
        let Some(row) = self.items.get(&id).and_then(|history| history.last()) else {
            return false;
        };
        let Content::Method { checklist, .. } = &row.content else {
            return false;
        };
        self.items.len() == 1
            && row.binding.is_none()
            && !row.portable_needs().any()
            && checklist.len() == 1
            && checklist[0] == super::experience::Proposal::Check.text()
    }

    fn get(&self, id: Uuid, revision: u32) -> Result<&Revision> {
        let index = revision.checked_sub(1).ok_or(Stale)? as usize;
        self.items
            .get(&id)
            .and_then(|history| history.get(index))
            .ok_or(Stale)
    }

    fn append(&mut self, id: Uuid, expected: u32, row: Revision) -> Result<()> {
        if id.is_nil() || row.created_at_ms == 0 {
            return Err(Invalid);
        }
        let history = self.items.get(&id);
        if expected == u32::MAX || history.map_or(0, Vec::len) != expected as usize {
            return Err(Stale);
        }
        if let Some(last) = history.and_then(|v| v.last()) {
            if row.created_at_ms < last.created_at_ms
                || std::mem::discriminant(&last.content) != std::mem::discriminant(&row.content)
            {
                return Err(Stale);
            }
        }
        row.content.validate()?;
        self.items.entry(id).or_default().push(row);
        Ok(())
    }

    pub(crate) fn apply(&mut self, change: Change, now_ms: u64) -> Result<()> {
        let (id, expected, content, restored_from, needs) = match change {
            Change::Save {
                id,
                expected_revision,
                content,
            } => {
                let mut pending = self
                    .items
                    .get(&id)
                    .and_then(|v| v.last())
                    .map_or_else(Needs::default, |v| v.needs);
                if pending.satisfied(&content) {
                    pending = Needs::default();
                }
                (id, expected_revision, content, None, pending)
            }
            // Only the host has the project and the native memory policy.
            Change::BindContext { .. } => return Err(Invalid),
            Change::Rollback {
                id,
                expected_revision,
                target_revision,
            } => {
                if target_revision >= expected_revision {
                    return Err(Stale);
                }
                let old = self.get(id, target_revision)?;
                let mut copy = old.content.clone();
                if let Content::Method {
                    context_refs,
                    capability_lock_refs,
                    ..
                } = &mut copy
                {
                    context_refs.clear();
                    capability_lock_refs.clear();
                }
                (
                    id,
                    expected_revision,
                    copy,
                    Some(target_revision),
                    old.portable_needs(),
                )
            }
        };
        let binding = if restored_from.is_none() {
            self.get(id, expected)
                .ok()
                .filter(|prior| prior.content.references() == content.references())
                .and_then(|prior| prior.binding.clone())
        } else {
            None
        };
        self.append(
            id,
            expected,
            Revision {
                binding,
                content,
                created_at_ms: now_ms,
                restored_from,
                needs,
            },
        )
    }

    pub(crate) fn preview(
        &self,
        id: Uuid,
        revision: u32,
        values: &BTreeMap<String, String>,
        sample: bool,
    ) -> Result<Preview> {
        let row = self.get(id, revision)?;
        let text = row.content.render(values)?;
        if sample {
            share::check(&text)?;
        }
        let (context, locks) = if sample || row.needs.any() {
            (&[][..], &[][..])
        } else {
            row.content.references()
        };
        Ok(Preview {
            id,
            revision,
            text,
            sample,
            requires_rebind: row.needs.any(),
            context_refs: context.to_vec(),
            capability_lock_refs: locks.to_vec(),
        })
    }

    /// Only the trusted completion owner supplies this receipt and its original pin.
    pub(crate) fn record_verified(
        &mut self,
        id: Uuid,
        revision: u32,
        run_id: Uuid,
        completed_at_ms: u64,
        sample: bool,
    ) -> Result<()> {
        if sample {
            return Ok(());
        }
        let row = self.get(id, revision)?;
        if row.needs.any() || run_id.is_nil() || completed_at_ms < row.created_at_ms {
            return Err(Stale);
        }
        if let Some(old) = self.completed.get(&run_id) {
            return if (old.id, old.revision) == (id, revision) {
                Ok(())
            } else {
                Err(Stale)
            };
        }
        self.completed.insert(
            run_id,
            Event {
                id,
                revision,
                at_ms: completed_at_ms,
            },
        );
        Ok(())
    }

    #[cfg(test)]
    fn view(&self, now_ms: u64) -> Value {
        self.view_with(now_ms, |row| row.needs.any())
    }

    fn view_with(&self, now_ms: u64, requires_rebind: impl Fn(&Revision) -> bool) -> Value {
        let mut counts = BTreeMap::new();
        let mut first = None;
        let mut events = self.completed.iter().filter_map(|(run_id, e)| {
            let row = self.get(e.id, e.revision).ok()?;
            (!run_id.is_nil()
                && !row.needs.any()
                && (row.created_at_ms..=now_ms).contains(&e.at_ms))
            .then_some((e, &row.content))
        });
        for (event, content) in events.clone() {
            *counts.entry((event.id, event.revision)).or_insert(0usize) += 1;
            if matches!(content, Content::Method { .. }) {
                let pair = (event.at_ms, event.id);
                first = Some(first.map_or(pair, |old| pair.min(old)));
            }
        }
        let mut items = Vec::with_capacity(self.items.len());
        for (id, history) in &self.items {
            let mut revisions = Vec::with_capacity(history.len());
            for (i, row) in history.iter().enumerate() {
                let revision = i as u32 + 1;
                let count = counts.get(&(*id, revision)).copied().unwrap_or_default();
                revisions.push(json!({
                    "revision": revision,
                    "parentRevision": (i > 0).then_some(i),
                    "restoredFrom": row.restored_from,
                    "createdAtMs": row.created_at_ms,
                    "content": row.content,
                    "requiresRebind": requires_rebind(row),
                    "verified": count >= 2,
                    "completedRuns": count
                }));
            }
            items.push(json!({"id": id, "currentRevision": history.len(), "revisions": revisions}));
        }
        // This personal book represents a single local user. A new version of
        // the same method can qualify, but a different method cannot.
        let reused = first.and_then(|(start, id)| {
            let end = start.checked_add(WINDOW_MS)?;
            (now_ms >= end).then(|| {
                events.any(|(e, content)| {
                    matches!(content, Content::Method { .. })
                        && e.id == id
                        && e.at_ms > start
                        && e.at_ms <= end
                })
            })
        });
        json!({
            "items": items,
            "reuse": {
                "eligibleUsers": u8::from(reused.is_some()),
                "reusedUsers": u8::from(reused == Some(true)),
                "rate": reused.map(u8::from),
                "pauseTemplateExpansion": reused != Some(true)
            }
        })
    }
}
