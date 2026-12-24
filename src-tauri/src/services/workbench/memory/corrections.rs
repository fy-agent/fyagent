//! Keep hashes for counting only. The latest verified correction is included
//! in a review draft only after it qualifies. No raw transcript is retained.
use super::*;
use crate::codex_experience::Scope as VerifiedScope;
use sha2::{Digest, Sha256};

const WEEK: i64 = 7 * 24 * 60 * 60 * 1_000;
const MAX_RECORDS: usize = 512;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Correction {
    binding: String,
    proposal: Proposal,
    task: String,
    message: String,
    #[serde(default)]
    context: String,
    epoch: u64,
    at: i64,
    draft: Option<String>,
}

fn fingerprint(fields: &[&str]) -> String {
    let mut h = Sha256::new();
    for f in fields {
        h.update((f.len() as u64).to_be_bytes());
        h.update(f.as_bytes());
    }
    format!("{:x}", h.finalize())
}

// Keep a native grant tied to the same desktop, account and physical project.
// New conversations within this grant may share a rule. Turns and threads
// purposely belong only to the individual evidence keys below.
pub(super) fn context_key(scope: &VerifiedScope<'_>) -> String {
    fingerprint(&[
        "experience-v1",
        scope.desktop_user,
        scope.account,
        scope.project,
        scope.directory,
        scope.work_kind,
        &scope.grant_epoch.to_string(),
    ])
}

impl Library {
    pub(super) fn draft_context(&self, id: &str) -> Option<&str> {
        self.corrections
            .iter()
            .find(|r| r.draft.as_deref() == Some(id))
            .map(|r| r.context.as_str())
            .filter(|v| !v.is_empty())
    }

    pub(super) fn suggestion(&self, c: &Capture, binding: &str) -> Option<Proposal> {
        if c.source.origin != Origin::Conversation {
            return Proposal::suggest(c);
        }
        let rule = Proposal::correction(&c.text)?.0;
        self.corrections
            .iter()
            .find(|r| {
                r.draft.as_ref() == Some(&c.id)
                    && !r.context.is_empty()
                    && r.binding == binding
                    && r.proposal == rule
                    && recent(r.at, now() as i64)
            })
            .map(|r| r.proposal)
    }
}

fn recent(at: i64, current: i64) -> bool {
    at > 0 && at <= current && current - at <= WEEK
}

impl Workspace {
    // Called by the native submission adapter only after both the live
    // binding and the exact user-input digest have been checked twice.
    pub(in crate::services::workbench) fn record_correction(
        &self,
        mut doc: Loaded,
        scope: &VerifiedScope<'_>,
        message: &str,
        at: i64,
        prompt: &str,
        revision: &str,
    ) -> Result<()> {
        if !crate::settings::codex_experience_enabled() {
            return Ok(());
        }
        let Some((proposal, explicit)) = Proposal::correction(prompt) else {
            return Ok(());
        };
        let current = now() as i64;
        let binding = self.proposal_binding(revision);
        let context = context_key(scope);
        if !recent(at, current)
            || message.is_empty()
            || scope.grant_epoch == 0
            || scope.project != self.id.to_string()
            || scope.work_kind != "proposal"
            || self.active_proposal_binding().as_ref() != Some(&binding)
        {
            return Err(Stale);
        }
        let lib = &mut doc.library;
        if !lib.available(self.id, &binding, proposal) {
            return Ok(());
        }
        let key = fingerprint(&[
            scope.desktop_user,
            scope.account,
            scope.thread,
            scope.turn,
            message,
        ]);
        // Keep only original tasks. A replay, restore or repeated follow-up
        // cannot generate another review card or count as another task.
        if lib.corrections.iter().any(|r| r.message == key) {
            return Ok(());
        }
        let mut expired = BTreeSet::new();
        lib.corrections.retain(|r| {
            if r.at < current - WEEK {
                if let Some(id) = &r.draft {
                    expired.insert(id.clone());
                }
                return false;
            }
            true
        });
        lib.drafts.retain(|d| !expired.contains(&d.capture.id));
        let task = fingerprint(&[scope.desktop_user, scope.account, scope.task]);
        let mut tasks = BTreeSet::from([task.as_str()]);
        for r in &lib.corrections {
            if r.binding == binding
                && r.proposal == proposal
                && r.context == context
                && recent(r.at, current)
            {
                if r.draft.is_some() {
                    return Ok(());
                }
                if r.epoch == scope.grant_epoch {
                    tasks.insert(&r.task);
                }
            }
        }
        if lib.corrections.len() >= MAX_RECORDS {
            return Ok(());
        }
        let draft = if explicit || tasks.len() >= 3 {
            let capture = Capture {
                id: Uuid::new_v4().to_string(),
                revision: 1,
                text: text_value(prompt)?,
                source: policy::Provenance {
                    origin: Origin::Conversation,
                    locator: "Codex 本人发言".into(),
                    captured_at: at / 1000,
                },
                confidence: Confidence::Unknown,
            };
            capture
                .validate(timestamp(), &lib.floors)
                .map_err(|_| UnsafeInput)?;
            let id = capture.id.clone();
            lib.drafts.push(Draft {
                project: self.id,
                capture,
            });
            Some(id)
        } else {
            None
        };
        lib.corrections.push(Correction {
            binding,
            proposal,
            task,
            message: key,
            context,
            epoch: scope.grant_epoch,
            at,
            draft,
        });
        self.write_memory(&mut doc).map(|_| ())
    }
}
