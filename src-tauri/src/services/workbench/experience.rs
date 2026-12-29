//! Only native, explicitly accepted instructions can enter a proposal.
//! Matches never change the original capture or grant access to other tasks.
pub mod activation;
pub mod card;
mod classify;
pub mod health;
mod intent;
mod privacy;
pub(crate) mod query;
mod safety;

use super::{privacy::sensitive, Workspace};
use crate::services::memory_policy::{Capture, Origin};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Proposal {
    Lead,
    Check,
}

impl Proposal {
    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::Lead => "开头先给出是否建议合作的判断。",
            Self::Check => "单列没有官方依据的优惠。",
        }
    }

    pub(super) fn suggest(capture: &Capture) -> Option<Self> {
        let (rule, explicit) = Self::correction(&capture.text)?;
        (capture.source.origin == Origin::Manual && explicit).then_some(rule)
    }

    pub(super) fn correction(raw: &str) -> Option<(Self, bool)> {
        let text = raw.trim();
        if sensitive(text)
            || !safety::safe_utterance(text)
            || privacy::quoted_or_forwarded(text)
            || intent::except_for_turn(text)
        {
            return None;
        }
        match classify::classify(text)? {
            ("lead", explicit) => Some((Self::Lead, explicit)),
            ("check", explicit) => Some((Self::Check, explicit)),
            _ => None,
        }
    }
}

pub(super) fn matches_task(text: &str) -> bool {
    !sensitive(text) && !intent::except_for_turn(text) && intent::proposal_request(text)
}

impl Workspace {
    // A tenant can select another Codex source in the same project. Pin the
    // original choice to the active native route, not the displayed name.
    pub(super) fn proposal_binding(&self, revision: &str) -> String {
        let bytes = format!(
            "proposal-v1\0{}\0{}\0{}\0{}",
            self.tenant, self.id, self.route, revision
        );
        format!("{:x}", Sha256::digest(bytes))
    }

    pub(super) fn active_proposal_binding(&self) -> Option<String> {
        let source = self.source().ok()??;
        Some(self.proposal_binding(&source.revision))
    }
}

/// Host-only binding. A CLI event, URL or renderer payload has no authority to
/// construct a verified submission. Never look up stored text without a proof.
pub fn submit_for_workspace(
    db: std::sync::Arc<crate::Database>,
    raw: &[u8],
    proof: Option<crate::codex_experience::Submission<'_>>,
) -> serde_json::Value {
    use crate::codex_experience::{submit, Selection};
    let Some((tenant, revision)) = proof.as_ref().map(|p| (p.tenant, p.revision)) else {
        return serde_json::json!({});
    };
    let incoming = proof
        .as_ref()
        .and_then(|p| p.incoming.as_ref())
        .map(|input| (input.message, input.response_ms));
    let mut first_revision = None;
    submit(raw, proof, |scope, prompt| {
        if !crate::settings::codex_experience_enabled() || scope.work_kind != "proposal" {
            return None;
        }
        let workspace = Workspace::open(db.clone()).ok()?;
        if tenant != workspace.tenant.to_string() || scope.project != workspace.id.to_string() {
            return None;
        }
        let source = workspace.source().ok()??.selection();
        if revision != source.revision || scope.account != source.source_id {
            return None;
        }
        let doc = workspace.load_memory().ok()?;
        let rechecking = first_revision.is_some();
        if *first_revision.get_or_insert(doc.revision) != doc.revision {
            return None;
        }
        if !matches_task(prompt) {
            // The second lookup happens only after the native reader verifies
            // and records an incoming response. A plain hook cannot teach.
            if let (true, Some((message, at))) = (rechecking, incoming) {
                workspace
                    .record_correction(doc, scope, message, at, prompt, revision)
                    .ok()?;
            }
            return Some(Selection::default());
        }
        let choices = doc.library.for_hook(&workspace, revision, scope);
        workspace.active().then_some(Selection {
            lead: choices.0,
            check: choices.1,
        })
    })
}

/// Exact local source for an adopted decision. No assistant paraphrase,
/// activation count, or internal account identifier is returned.
#[derive(Clone, PartialEq, Eq)]
pub struct Decision {
    pub quotation: String,
    pub captured_at_ms: i64,
    pub applied_rule: &'static str,
}

/// A user-initiated read only. The query is the verified prompt itself.
/// The caller must keep the quotation out of the privileged hook response.
pub fn lookup_for_workspace(
    db: std::sync::Arc<crate::Database>,
    raw: &[u8],
    proof: Option<crate::codex_experience::Submission<'_>>,
) -> Vec<Decision> {
    use crate::codex_experience::{submit, Selection};
    let Some(mut proof) = proof else {
        return Vec::new();
    };
    // A lookup never advances a cursor or creates a new experience.
    proof.incoming = None;
    let (tenant, revision) = (proof.tenant, proof.revision);
    let mut preview = None;
    let mut confirmed = Vec::new();
    submit(raw, Some(proof), |scope, query| {
        if !crate::settings::codex_experience_enabled()
            || scope.work_kind != "proposal"
            || query.len() > 512
            || sensitive(query)
        {
            return None;
        }
        let workspace = Workspace::open(db.clone()).ok()?;
        if tenant != workspace.tenant.to_string() || scope.project != workspace.id.to_string() {
            return None;
        }
        let source = workspace.source().ok()??.selection();
        if source.revision != revision || scope.account != source.source_id {
            return None;
        }
        let doc = workspace.load_memory().ok()?;
        let stamp = doc.revision?;
        let rows = doc.library.decisions(&workspace, revision, scope, query);
        if !workspace.active() {
            return None;
        }
        if let Some((old, previous)) = preview.take() {
            if old != stamp || previous != rows {
                return None;
            }
            confirmed = rows;
        } else {
            preview = Some((stamp, rows));
        }
        Some(Selection::default())
    });
    confirmed
}
