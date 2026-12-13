use super::super::{Content, ContextRef, LocalBinding, Revision};
use super::*;
use crate::services::memory_policy::{self as policy, Scope};
use std::collections::BTreeSet;

const LIMIT: usize = 8;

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
                self.valid_method_sources(&bindings)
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

    fn valid_method_sources(&self, items: &[ContextRef]) -> Result<()> {
        if items.is_empty() || items.len() > LIMIT || !self.active() {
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
        let mut unique = BTreeSet::new();
        for entry in items {
            if entry.id.is_nil() || !unique.insert(entry.id) || entry.version == 0 {
                return Err(Stale);
            }
            let id = entry.id.to_string();
            if !inspection.visible.iter().any(|m| {
                m.id == id
                    && m.revision == entry.version
                    && matches!(m.scope, Scope::User(_))
                    && !privacy::sensitive(&m.text)
            }) {
                return Err(Stale);
            }
        }
        Ok(())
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
            self.valid_method_sources(&binding.items)
        }
    }
}
