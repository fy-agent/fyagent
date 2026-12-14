use serde::{Deserialize, Serialize};

/// Supplied by the desktop host, never deserialized from IPC.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Focus {
    pub window_id: String,
    pub epoch: u64,
    pub focused: bool,
    pub safe_input: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Source {
    pub source_id: String,
    pub revision: String,
    pub model: String,
    pub billing: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RewriteError {
    UnsafeInput,
    NotFocused,
    InvalidSelection,
    TooLong,
    Stale,
    Expired,
    SourceChanged,
    Unavailable,
    Offline,
    NeedsAuth,
    Failed,
    PendingVerification,
    Storage,
    InvalidResult,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SaveRequest {
    pub text: String,
    pub document_revision: u64,
    pub acknowledge_pending_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SelectionRequest {
    pub text: String,
    pub document_revision: u64,
    pub start: usize,
    pub end: usize,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ConfirmRequest {
    pub draft_id: String,
    pub draft_version: u64,
    pub document_revision: u64,
    pub start: usize,
    pub end: usize,
}

#[derive(Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReplaceRequest {
    pub action_id: String,
    pub draft_id: String,
    pub draft_version: u64,
    pub document_revision: u64,
    pub start: usize,
    pub end: usize,
}

#[derive(Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UndoRequest {
    pub action_id: String,
    pub replace_action_id: String,
    pub document_revision: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Review {
    pub draft_id: String,
    pub draft_version: u64,
    pub document_revision: u64,
    pub original: String,
    pub model: String,
    pub billing: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Draft {
    pub draft_id: String,
    pub draft_version: u64,
    pub original: String,
    pub proposed: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ActionKind {
    Replace,
    Undo,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Receipt {
    pub kind: ActionKind,
    pub action_id: String,
    pub confirmed_version: u64,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Snapshot {
    pub text: String,
    pub document_revision: u64,
    pub draft: Option<Draft>,
    pub receipt: Option<Receipt>,
    pub pending_id: Option<String>,
}
