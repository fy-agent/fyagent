use super::*;
use crate::services::workbench::experience::{matches_task, Proposal};
use std::borrow::Cow;

/// Separate from ordinary memories. Exports, file projections, handoffs and
/// reusable methods cannot accidentally promote a task-only preference.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Accepted {
    pub(super) item: MemoryItem,
    pub(super) proposal: Proposal,
    pub(super) binding: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) quote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    context: Option<String>,
    // The check and its approval share one encrypted compare-and-swap. It
    // cannot be exported in a generic method pack or applied to other jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    check: Option<methods::Book>,
}

impl Library {
    pub(super) fn available(&self, project: Uuid, binding: &str, proposal: Proposal) -> bool {
        !self.proposals.iter().any(|record| {
            record.proposal == proposal
                && record.binding == binding
                && access(&record.item, project).is_some()
                && self.floors.permits(&record.item)
        })
    }

    pub(super) fn adopt(
        &mut self,
        project: Uuid,
        draft: Capture,
        proposal: Proposal,
        binding: String,
    ) -> Result<()> {
        if self.suggestion(&draft, &binding) != Some(proposal)
            || !self.available(project, &binding, proposal)
        {
            return Err(Stale);
        }
        let review = policy::Review {
            text: proposal.text().to_owned(),
            scope: UserScope::Project {
                project_id: project.to_string(),
                allowed_agents: BTreeSet::from(["codex".to_owned()]),
            },
            expiry: Expiry::Manual,
            rule_key: None,
        };
        let item = draft
            .confirm(draft.revision, review, timestamp(), &self.floors)
            .map_err(|_| Stale)?;
        let context = match draft.source.origin {
            Origin::Conversation => Some(self.draft_context(&draft.id).ok_or(Stale)?.to_owned()),
            Origin::Manual => None,
            _ => return Err(UnsafeInput),
        };
        let check = if proposal == Proposal::Check {
            let id = Uuid::parse_str(&item.id).map_err(|_| Stale)?;
            let book = methods::Book::default()
                .with_proposal_check(id, 0, now())
                .map_err(|_| Stale)?;
            if !book.reviewed_check(&item.id) {
                return Err(Stale);
            }
            Some(book)
        } else {
            None
        };
        self.proposals.push(Accepted {
            check,
            context,
            item,
            proposal,
            binding,
            quote: (draft.source.origin == Origin::Conversation).then_some(draft.text),
        });
        Ok(())
    }

    pub(super) fn update_proposal(
        &mut self,
        project: Uuid,
        id: Uuid,
        version: u64,
        pause: Option<bool>,
    ) -> Result<bool> {
        let key = id.to_string();
        let Some(index) = self.proposals.iter().position(|r| r.item.id == key) else {
            return Ok(false);
        };
        let item = &mut self.proposals[index].item;
        if item.revision != version || !self.floors.permits(item) || access(item, project).is_none()
        {
            return Err(Stale);
        }
        if let Some(paused) = pause {
            if item.paused == paused {
                return Err(Stale);
            }
            item.revision = version.checked_add(1).ok_or(Storage)?;
            item.paused = paused;
        } else {
            // There is nothing to erase outside this store: proposal records
            // can never be projected. Advance the existing floor atomically.
            policy::revoke(item, version, &mut self.floors, policy::Action::Withdraw)
                .map_err(|_| Stale)?;
            self.proposals.remove(index);
        }
        Ok(true)
    }

    pub(in crate::services::workbench) fn for_task(
        &self,
        workspace: &Workspace,
        revision: &str,
        prompt: &str,
    ) -> Cow<'_, [MemoryItem]> {
        let mut items = Cow::Borrowed(self.items.as_slice());
        if self.proposals.is_empty()
            || !crate::settings::codex_experience_enabled()
            || !matches_task(prompt)
        {
            return items;
        }
        for record in self.matching_records(workspace, revision, None) {
            // Existing native policy rechecks exclusions and team rules
            // during both preview and delivery.
            items.to_mut().push(record.item.clone());
        }
        items
    }

    pub(in crate::services::workbench) fn for_hook(
        &self,
        workspace: &Workspace,
        revision: &str,
        scope: &crate::codex_experience::Scope<'_>,
    ) -> (bool, bool) {
        let mut lead = false;
        let mut check = false;
        for record in self.matching_records(workspace, revision, Some(scope)) {
            match record.proposal {
                Proposal::Lead => lead = true,
                Proposal::Check => check = true,
            }
        }
        (lead, check)
    }

    fn matching_records(
        &self,
        workspace: &Workspace,
        revision: &str,
        scope: Option<&crate::codex_experience::Scope<'_>>,
    ) -> impl Iterator<Item = &Accepted> {
        let context = scope.map(super::corrections::context_key);
        let binding = workspace.proposal_binding(revision);
        let id = workspace.id.to_string();
        self.proposals.iter().filter(move |record| {
            let m = &record.item;
            record.binding == binding
                && m.text == record.proposal.text()
                && match record.proposal {
                    Proposal::Lead=>record.check.is_none(),
                    Proposal::Check=>record.check.as_ref().is_some_and(|book|book.reviewed_check(&m.id)),
                }
                && match m.source.origin {
                    Origin::Manual=>record.context.is_none(),
                    Origin::Conversation=>context.is_some() && record.context==context,
                    _=>false,
                }
                && m.confidence == Confidence::UserConfirmed
                && m.rule_key.is_none()
                && matches!(m.expiry, Expiry::Manual)
                && !m.paused
                && self.floors.permits(m)
                && matches!(&m.scope, Scope::User(UserScope::Project{ project_id, allowed_agents })
                    if project_id == &id && allowed_agents.len() == 1 && allowed_agents.contains("codex"))
        })
    }
}

impl Library {
    pub(in crate::services::workbench) fn decisions(
        &self,
        workspace: &Workspace,
        revision: &str,
        scope: &crate::codex_experience::Scope<'_>,
        query: &str,
    ) -> Vec<experience::Decision> {
        let Some(phrase) = experience::query::phrase(query) else {
            return Vec::new();
        };
        let mut found: Vec<_> = self
            .matching_records(workspace, revision, Some(scope))
            .filter_map(|r| {
                let quote = r.quote.as_deref()?;
                if r.item.source.origin != Origin::Conversation
                    || Proposal::correction(quote)?.0 != r.proposal
                    || !(quote.contains(phrase) || r.proposal.text().contains(phrase))
                {
                    return None;
                }
                Some(experience::Decision {
                    quotation: quote.to_owned(),
                    captured_at_ms: r.item.source.captured_at * 1000,
                    applied_rule: r.proposal.text(),
                })
            })
            .collect();
        found.sort_by_key(|r| std::cmp::Reverse(r.captured_at_ms));
        found
    }
}
