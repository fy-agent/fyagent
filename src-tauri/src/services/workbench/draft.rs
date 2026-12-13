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

#[derive(PartialEq)]
pub(super) struct Cursor(Uuid, Option<Uuid>);

impl Host {
    pub(crate) fn draft(&self, ctx: &Workspace) -> Result<Option<FirstDraft>> {
        let mut cursor = self.drafts.lock().map_err(|_| Storage)?;
        let doc = store::read::<Record>(&ctx.key("first")).map_err(storage)?;
        *cursor = Some(Cursor(ctx.id, doc.stamp));
        Ok(doc.value.draft)
    }
    pub(crate) fn update_draft(
        &self,
        ctx: &Workspace,
        draft: Option<FirstDraft>,
    ) -> Result<Option<FirstDraft>> {
        let mut cursor = self.drafts.lock().map_err(|_| Storage)?;
        let key = ctx.key("first");
        let doc = store::read::<Record>(&key).map_err(storage)?;
        if *cursor != Some(Cursor(ctx.id, doc.stamp)) {
            return Err(Stale);
        }
        let last = if let Some(ref d) = draft {
            if d.content.len() > 65536 {
                return Err(TooLong);
            }
            if d.content.contains('\0') {
                return Err(UnsafeInput);
            }
            if doc.value.draft.as_ref() == Some(d) {
                return Ok(draft);
            }
            if d.updated_at_ms <= doc.value.last || d.updated_at_ms > now().saturating_add(1000) {
                return Err(Stale);
            }
            d.updated_at_ms
        } else {
            now().max(doc.value.last)
        };
        let value = Record { last, draft };
        let next = store::write(&key, doc.stamp, &value, || ctx.active()).map_err(storage)?;
        let readback = store::read::<Record>(&key).map_err(storage)?;
        if readback.stamp != Some(next) || readback.value != value {
            return Err(Stale);
        }
        *cursor = Some(Cursor(ctx.id, Some(next)));
        Ok(readback.value.draft)
    }
}
