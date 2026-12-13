//! The version observed by the requesting editor, never a process-wide
//! cursor or device time, is the write precondition. Clear keeps a tombstone.
use super::*;
use crate::services::external_agents::AgentCatalogId;
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FirstDraft {
    pub content: String,
    pub preferred_agent_id: Option<AgentCatalogId>,
    pub updated_at_ms: u64,
}
#[derive(Default, Serialize, Deserialize, PartialEq)]
struct Record {
    last: u64,
    draft: Option<FirstDraft>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DraftView {
    pub draft: Option<FirstDraft>,
    pub revision: Option<Uuid>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SaveDraft {
    pub expected_revision: Option<Uuid>,
    pub draft: FirstDraft,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ClearDraft {
    pub expected_revision: Option<Uuid>,
}

impl Host {
    pub(crate) fn draft(&self, ctx: &Workspace) -> Result<DraftView> {
        let doc = store::read::<Record>(&ctx.key("first")).map_err(storage)?;
        Ok(DraftView {
            draft: doc.value.draft,
            revision: doc.stamp,
        })
    }
    pub(crate) fn update_draft(
        &self,
        ctx: &Workspace,
        expected: Option<Uuid>,
        draft: Option<FirstDraft>,
    ) -> Result<DraftView> {
        if let Some(ref d) = draft {
            if d.content.len() > 65536 {
                return Err(TooLong);
            }
            if d.content.contains('\0') || d.updated_at_ms == 0 || d.updated_at_ms > now() + 1000 {
                return Err(UnsafeInput);
            }
        }
        ctx.anchor()?;
        let value = Record { last: now(), draft };
        let next =
            store::write(&ctx.key("first"), expected, &value, || ctx.active()).map_err(storage)?;
        let saved = self.draft(ctx)?;
        if saved.revision != Some(next) || saved.draft != value.draft {
            return Err(Stale);
        }
        Ok(saved)
    }
}
