use super::super::{Content, ContextRef, LocalBinding, Revision};
use super::*;
use crate::services::memory_policy::{self as policy, Scope};
use std::{cell::OnceCell, collections::BTreeSet};

const LIMIT: usize = 8;

// Reused only during one read of the personal book. Never use a cached
// preview to authorize a send. Unbound, optional entries can be deselected.
#[derive(Default)]
struct Sources {
    required: Vec<policy::MemoryItem>,
    users: BTreeMap<Uuid, policy::MemoryItem>,
}

impl Sources {
    fn validate(&self, items: &[ContextRef]) -> Result<()> {
        if items.is_empty() || items.len() > LIMIT {
            return Err(Stale);
        }
        let mut unique = BTreeSet::new();
        let mut selected = Vec::with_capacity(items.len());
        for entry in items {
            if entry.id.is_nil() || !unique.insert(entry.id) || entry.version == 0 {
                return Err(Stale);
            }
            let item = self.users.get(&entry.id).ok_or(Stale)?;
            if item.revision != entry.version || privacy::sensitive(&item.text) {
                return Err(Stale);
            }
            selected.push(item);
        }
        if !policy::conflicting_keys(self.required.iter().chain(selected)).is_empty() {
            return Err(Stale);
        }
        Ok(())
    }
}

impl Workspace {
    // A plain edit may retain the previous revision's links, never replace
    // them or manufacture a capability. Only bindContext can add personal IDs.
    pub(super) fn apply_method_change(
        &self,
        book: &mut Book,
        change: Change,
    ) -> std::result::Result<(), Error> {
        match change {
            Change::BindContext {
                id,
                expected_revision,
                bindings,
            } => {
                self.method_sources()
                    .and_then(|sources| sources.validate(&bindings))
                    .map_err(|_| Error::Stale)?;
                let previous = book.get(id, expected_revision)?;
                let mut content = previous.content.clone();
                let Content::Method { context_refs, .. } = &mut content else {
                    return Err(Error::Invalid);
                };
                *context_refs = bindings.iter().map(|item| item.id).collect();
                let mut needs = previous.needs;
                needs.context = false;
                book.append(
                    id,
                    expected_revision,
                    Revision {
                        content,
                        created_at_ms: now(),
                        restored_from: None,
                        needs,
                        binding: Some(LocalBinding {
                            project: self.id,
                            route: self.route,
                            items: bindings,
                        }),
                    },
                )
            }
            Change::Save {
                id,
                expected_revision,
                ref content,
            } => {
                let previous = if expected_revision == 0 {
                    (&[][..], &[][..])
                } else {
                    book.get(id, expected_revision)?.content.references()
                };
                if content.references() != previous {
                    return Err(Error::Unsafe);
                }
                book.apply(change, now())
            }
            Change::Rollback { .. } => book.apply(change, now()),
        }
    }

    fn method_sources(&self) -> Result<Sources> {
        if !self.active() {
            return Err(Stale);
        }
        let doc = self.load_memory()?;
        let project = self.id.to_string();
        let team = self.team_policy()?;
        let context = policy::Context {
            project_id: Some(&project),
            agent: "codex",
            now: chrono::Utc::now().timestamp(),
            excluded: &BTreeSet::new(),
            prefer_project: &BTreeSet::new(),
            team: team.lease(),
        };
        let inspection = policy::inspect(&doc.library.items, &doc.library.floors, &context)
            .map_err(|_| Stale)?;
        let mut sources = Sources::default();
        for item in inspection.visible {
            match item.scope {
                Scope::User(_) => {
                    let id = Uuid::parse_str(&item.id).map_err(|_| Stale)?;
                    if id.to_string() != item.id || sources.users.insert(id, item.clone()).is_some()
                    {
                        return Err(Stale);
                    }
                }
                Scope::TeamReadOnly { required: true, .. } => {
                    if privacy::sensitive(&item.text) {
                        return Err(Stale);
                    }
                    sources.required.push(item.clone());
                }
                _ => {}
            }
        }
        Ok(sources)
    }

    pub(super) fn bound_methods_view(&self, book: &Book) -> Value {
        let sources = OnceCell::new();
        let mut view = book.view_with(now(), |row| {
            self.validate_binding(row, None, &sources).is_err()
        });
        view["scope"] = json!(self.scope);
        view
    }

    // A ticket pins the exact historical revision. The actual send must still
    // include each linked user record in the newly resolved, reviewed context.
    pub(in crate::services::workbench) fn check_method_binding(
        &self,
        book: &Book,
        pin: Pin,
        selected: Option<&BTreeMap<Uuid, u64>>,
    ) -> Result<()> {
        let row = book.get(pin.id, pin.revision).map_err(translate)?;
        self.validate_binding(row, selected, &OnceCell::new())
    }

    fn validate_binding(
        &self,
        row: &Revision,
        selected: Option<&BTreeMap<Uuid, u64>>,
        sources: &OnceCell<Option<Sources>>,
    ) -> Result<()> {
        let (refs, locks) = row.content.references();
        if row.needs.any() || !locks.is_empty() {
            return Err(Stale);
        }
        if refs.is_empty() {
            return Ok(());
        }
        let binding = row.binding.as_ref().ok_or(Stale)?;
        if binding.project != self.id
            || binding.route != self.route
            || !binding
                .items
                .iter()
                .map(|item| item.id)
                .eq(refs.iter().copied())
        {
            return Err(Stale);
        }
        if let Some(selected) = selected {
            if binding
                .items
                .iter()
                .any(|item| selected.get(&item.id) != Some(&item.version))
            {
                return Err(Stale);
            }
            Ok(())
        } else {
            sources
                .get_or_init(|| self.method_sources().ok())
                .as_ref()
                .ok_or(Stale)?
                .validate(&binding.items)
        }
    }
}
