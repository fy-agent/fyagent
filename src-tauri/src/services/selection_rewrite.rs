//! One workbench document. The host serializes transitions with native focus
//! events and persists each checkpoint before publishing the new state.
mod types;
pub(crate) use types::*;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ops::Range,
    time::{Duration, Instant},
};
use uuid::Uuid;
use RewriteError::*;

const MAX_BYTES: usize = 64 * 1024;
const MAX_REVISION: u64 = (1 << 53) - 1;
const LOCK_TTL: Duration = Duration::from_secs(300);
type Result<T> = std::result::Result<T, RewriteError>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Checkpoint {
    version: u8,
    snapshot: Snapshot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_selection: Option<ConfirmRequest>,
}

#[derive(Clone)]
struct TargetLock {
    focus: Focus,
    source: Source,
    confirmation: ConfirmRequest,
    digest: [u8; 32],
    expires: Instant,
}

/// A move-only send permission. The network adapter can only obtain the
/// selected range; it cannot access the surrounding document or change it.
pub(crate) struct Delivery {
    target: TargetLock,
    selected: String,
}

impl Delivery {
    pub(crate) fn selection(&self) -> &str {
        &self.selected
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Action {
    Replace(ReplaceRequest),
    Undo(UndoRequest),
}

#[derive(Clone, Default)]
pub(crate) struct SelectionRewrite {
    snapshot: Snapshot,
    grant: Option<TargetLock>,
    preview: Option<TargetLock>,
    undo: Option<(Focus, Range<usize>)>,
    last_action: Option<Action>,
    sending: bool,
    pending_selection: Option<ConfirmRequest>,
}

fn check_focus(focus: &Focus) -> Result<()> {
    if !focus.safe_input {
        return Err(UnsafeInput);
    }
    if !focus.focused || focus.window_id.is_empty() {
        return Err(NotFocused);
    }
    Ok(())
}

fn check_text(text: &str) -> Result<()> {
    if text.len() > MAX_BYTES {
        return Err(TooLong);
    }
    if text.contains(['\0', '\r']) {
        return Err(InvalidSelection);
    }
    Ok(())
}

// Textareas count UTF-16 code units. Refuse a boundary inside a surrogate pair.
fn selected_range(text: &str, start: usize, end: usize) -> Result<Range<usize>> {
    if start >= end || end > text.len() {
        return Err(InvalidSelection);
    }
    let mut units = 0;
    let mut from = None;
    for (byte, ch) in text.char_indices() {
        if units == start {
            from = Some(byte);
        }
        units += ch.len_utf16();
        if units == end {
            let range = from.ok_or(InvalidSelection)?..byte + ch.len_utf8();
            if !text[range.clone()].trim().is_empty() {
                return Ok(range);
            }
            break;
        }
        if units > end {
            break;
        }
    }
    Err(InvalidSelection)
}

fn next(revision: u64) -> Result<u64> {
    if revision >= MAX_REVISION {
        return Err(Stale);
    }
    Ok(revision + 1)
}

fn valid_id(id: &str) -> bool {
    Uuid::parse_str(id).is_ok_and(|uuid| uuid.get_version_num() == 4 && uuid.to_string() == id)
}

impl TargetLock {
    fn verify(
        &self,
        focus: &Focus,
        document: &Snapshot,
        current: &ConfirmRequest,
    ) -> Result<Range<usize>> {
        check_focus(focus)?;
        if *focus != self.focus {
            return Err(NotFocused);
        }
        if Instant::now() >= self.expires {
            return Err(Expired);
        }
        if current != &self.confirmation || current.document_revision != document.document_revision
        {
            return Err(Stale);
        }
        let range = selected_range(&document.text, current.start, current.end)?;
        let digest: [u8; 32] = Sha256::digest(&document.text.as_bytes()[range.clone()]).into();
        if digest != self.digest {
            return Err(Stale);
        }
        Ok(range)
    }
}

impl SelectionRewrite {
    fn require_focus(&mut self, focus: &Focus) -> Result<()> {
        if let Err(error) = check_focus(focus) {
            self.grant = None;
            self.preview = None;
            self.undo = None;
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        self.snapshot.clone()
    }

    pub(crate) fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            version: 1,
            snapshot: self.snapshot(),
            pending_selection: self.pending_selection.clone(),
        }
    }

    pub(crate) fn restore(saved: Checkpoint) -> Result<Self> {
        let s = saved.snapshot;
        if saved.version != 1
            || s.document_revision > MAX_REVISION
            || check_text(&s.text).is_err()
            || s.pending_id.as_ref().is_some_and(|id| !valid_id(id))
            || s.draft.as_ref().is_some_and(|d| {
                !valid_id(&d.draft_id)
                    || !(1..=MAX_REVISION).contains(&d.draft_version)
                    || [&d.original, &d.proposed]
                        .iter()
                        .any(|t| t.trim().is_empty() || check_text(t).is_err())
            })
            || s.receipt.as_ref().is_some_and(|r| {
                !valid_id(&r.action_id)
                    || r.confirmed_version != s.document_revision
                    || s.draft.is_none()
            })
        {
            return Err(Storage);
        }
        if let Some(ref request) = saved.pending_selection {
            if s.pending_id.as_ref() != Some(&request.draft_id)
                || request.document_revision != s.document_revision
                || !(1..=MAX_REVISION).contains(&request.draft_version)
                || selected_range(&s.text, request.start, request.end).is_err()
            {
                return Err(Storage);
            }
        }
        Ok(Self {
            pending_selection: saved.pending_selection,
            snapshot: s,
            ..Self::default()
        })
    }

    pub(crate) fn recoverable(&self) -> Option<&ConfirmRequest> {
        if self.sending {
            return None;
        }
        self.pending_selection.as_ref()
    }
    /// Recovery restores only a copy. The original grant, focus proof and
    /// permission to replace must never survive a restart.
    pub(crate) fn recover_preview(&mut self, answer: String) -> Result<()> {
        let request = self.recoverable().ok_or(Stale)?;
        let range = selected_range(&self.snapshot.text, request.start, request.end)?;
        let proposed = answer.replace("\r\n", "\n");
        if proposed.trim().is_empty() || check_text(&proposed).is_err() {
            return Err(PendingVerification);
        }
        self.snapshot.draft = Some(Draft {
            draft_id: request.draft_id.clone(),
            draft_version: request.draft_version,
            original: self.snapshot.text[range].to_owned(),
            proposed,
        });
        self.pending_selection = None;
        self.snapshot.pending_id = None;
        self.preview = None;
        self.grant = None;
        self.undo = None;
        Ok(())
    }

    fn write_body(&mut self, text: String, revision: u64) -> Result<()> {
        if revision != self.snapshot.document_revision {
            return Err(Stale);
        }
        check_text(&text)?;
        if self.snapshot.text != text {
            self.snapshot.document_revision = next(revision)?;
            self.snapshot.text = text;
        }
        self.snapshot.receipt = None;
        self.grant = None;
        self.preview = None;
        self.undo = None;
        self.last_action = None;
        Ok(())
    }

    pub(crate) fn save(&mut self, focus: Focus, req: SaveRequest) -> Result<Snapshot> {
        self.require_focus(&focus)?;
        if self.sending
            || self.snapshot.pending_id != req.acknowledge_pending_id
            || (self.snapshot.pending_id.is_some() && req.text != self.snapshot.text)
        {
            return Err(PendingVerification);
        }
        self.write_body(req.text, req.document_revision)?;
        self.snapshot.pending_id = None;
        self.pending_selection = None;
        Ok(self.snapshot())
    }

    pub(crate) fn prepare(
        &mut self,
        focus: Focus,
        req: SelectionRequest,
        source: Source,
    ) -> Result<Review> {
        self.require_focus(&focus)?;
        if self.snapshot.pending_id.is_some() {
            return Err(PendingVerification);
        }
        check_text(&req.text)?;
        let range = selected_range(&req.text, req.start, req.end)?;
        if [
            &source.source_id,
            &source.revision,
            &source.model,
            &source.billing,
        ]
        .iter()
        .any(|item| item.trim().is_empty() || item.chars().any(char::is_control))
        {
            return Err(Unavailable);
        }
        let draft_version = next(self.snapshot.draft.as_ref().map_or(0, |d| d.draft_version))?;
        self.write_body(req.text, req.document_revision)?;
        let original = self.snapshot.text[range].to_owned();
        let review = Review {
            draft_id: Uuid::new_v4().to_string(),
            draft_version,
            document_revision: self.snapshot.document_revision,
            original,
            model: source.model.clone(),
            billing: source.billing.clone(),
        };
        self.grant = Some(TargetLock {
            focus,
            source,
            confirmation: ConfirmRequest {
                draft_id: review.draft_id.clone(),
                draft_version,
                document_revision: review.document_revision,
                start: req.start,
                end: req.end,
            },
            digest: Sha256::digest(review.original.as_bytes()).into(),
            expires: Instant::now() + LOCK_TTL,
        });
        Ok(review)
    }

    /// Persist the pending checkpoint before any external delivery.
    pub(crate) fn begin(
        &mut self,
        focus: Focus,
        req: ConfirmRequest,
        source: &Source,
    ) -> Result<Delivery> {
        if self.snapshot.pending_id.is_some() {
            return Err(PendingVerification);
        }
        let target = self.grant.take().ok_or(Stale)?;
        let range = target.verify(&focus, &self.snapshot, &req)?;
        if source != &target.source {
            return Err(SourceChanged);
        }
        self.pending_selection = Some(req.clone());
        self.snapshot.pending_id = Some(req.draft_id);
        self.sending = true;
        Ok(Delivery {
            target,
            selected: self.snapshot.text[range].to_owned(),
        })
    }

    pub(crate) fn finish(
        &mut self,
        delivery: Delivery,
        result: Result<String>,
    ) -> Result<Snapshot> {
        let Delivery { target, selected } = delivery;
        let request = &target.confirmation;
        if !self.sending || self.snapshot.pending_id.as_ref() != Some(&request.draft_id) {
            return Err(Stale);
        }
        self.sending = false;
        if matches!(result, Err(PendingVerification)) {
            return Err(PendingVerification);
        }
        self.snapshot.pending_id = None;
        self.pending_selection = None;
        let proposed = result?.replace("\r\n", "\n");
        if proposed.trim().is_empty() || check_text(&proposed).is_err() {
            return Err(InvalidResult);
        }
        self.snapshot.draft = Some(Draft {
            draft_id: request.draft_id.clone(),
            draft_version: request.draft_version,
            original: selected,
            proposed,
        });
        self.preview = Some(target);
        Ok(self.snapshot())
    }

    pub(crate) fn replace(&mut self, focus: Focus, req: ReplaceRequest) -> Result<Snapshot> {
        self.require_focus(&focus)?;
        if !valid_id(&req.action_id) {
            return Err(Stale);
        }
        if matches!(&self.last_action,Some(Action::Replace(previous)) if previous == &req) {
            return Ok(self.snapshot());
        }
        let target = self.preview.take().ok_or(Stale)?;
        let current = ConfirmRequest {
            draft_id: req.draft_id.clone(),
            draft_version: req.draft_version,
            document_revision: req.document_revision,
            start: req.start,
            end: req.end,
        };
        let range = target.verify(&focus, &self.snapshot, &current)?;
        let draft = self.snapshot.draft.as_ref().ok_or(Stale)?;
        if draft.draft_id != req.draft_id
            || draft.draft_version != req.draft_version
            || draft.original != self.snapshot.text[range.clone()]
        {
            return Err(Stale);
        }
        if self.snapshot.text.len() - range.len() + draft.proposed.len() > MAX_BYTES {
            return Err(TooLong);
        }
        let version = next(req.document_revision)?;
        self.undo = Some((focus, range.start..range.start + draft.proposed.len()));
        self.snapshot.text.replace_range(range, &draft.proposed);
        self.snapshot.document_revision = version;
        self.snapshot.receipt = Some(Receipt {
            kind: ActionKind::Replace,
            action_id: req.action_id.clone(),
            confirmed_version: version,
        });
        self.last_action = Some(Action::Replace(req));
        Ok(self.snapshot())
    }

    pub(crate) fn undo(&mut self, focus: Focus, req: UndoRequest) -> Result<Snapshot> {
        self.require_focus(&focus)?;
        if matches!(&self.last_action,Some(Action::Undo(previous)) if previous == &req) {
            return Ok(self.snapshot());
        }
        let (owner, range) = self.undo.take().ok_or(Stale)?;
        let draft = self.snapshot.draft.as_ref().ok_or(Stale)?;
        if owner != focus
            || !valid_id(&req.action_id)
            || req.action_id == req.replace_action_id
            || req.document_revision != self.snapshot.document_revision
            || !matches!(&self.last_action,Some(Action::Replace(previous)) if previous.action_id == req.replace_action_id)
            || self.snapshot.text.get(range.clone()) != Some(&draft.proposed)
        {
            return Err(Stale);
        }
        let version = next(req.document_revision)?;
        self.snapshot.text.replace_range(range, &draft.original);
        self.snapshot.document_revision = version;
        self.snapshot.receipt = Some(Receipt {
            kind: ActionKind::Undo,
            action_id: req.action_id.clone(),
            confirmed_version: version,
        });
        self.last_action = Some(Action::Undo(req));
        Ok(self.snapshot())
    }
}

#[cfg(test)]
mod tests;
