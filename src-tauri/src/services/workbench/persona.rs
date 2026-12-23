//! The source library is local. A separate, encrypted publication history ties
//! each confirmed projection to the actual file, not just the product name.
use super::{privacy, storage, store, Result, Workspace};
use crate::{
    config::{self, ExportDestination, Identity, Parent, RuleStage},
    services::{
        change_snapshot,
        managed_block::{self as block, Consent, Request, Target},
        selection_rewrite::RewriteError::*,
    },
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use uuid::Uuid;

mod codex;
mod omp;
mod opencode;
mod progress;
mod projection;
pub(crate) use progress::Control;
use progress::{Run, Stage};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
enum App {
    Codex,
    Opencode,
    Omp,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Scope {
    Personal,
    Project,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Usage {
    Always,
    Conditional,
    Manual,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Category {
    Instruction,
    Role,
    Method,
    Rule,
    Memory,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Document {
    id: Uuid,
    title: String,
    body: String,
    source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    usage: Option<Usage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    condition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    category: Option<Category>,
    version: u64,
    targets: Vec<App>,
}

#[derive(Deserialize, Default, Serialize)]
struct Library {
    documents: Vec<Document>,
    retired: BTreeSet<Uuid>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct State {
    scope: Scope,
    revision: Uuid,
    documents: Vec<Document>,
    last_receipt: Option<Uuid>,
    last_published: Vec<Publication>,
}

#[derive(Debug, Serialize)]
struct Publication {
    id: Uuid,
    targets: Vec<App>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Read {
    pub(crate) scope: Scope,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Save {
    scope: Scope,
    revision: Uuid,
    documents: Vec<Document>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Preview {
    pub(crate) scope: Scope,
    revision: Uuid,
    targets: Vec<App>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Apply {
    pub(crate) token: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Undo {
    scope: Scope,
    receipt: Uuid,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Status {
    Ready,
    Incomplete,
    Conflict,
    Unchanged,
    Written,
    Undone,
    Failed,
    Stopped,
    Restored,
    Unverified,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct FileResult {
    targets: Vec<App>,
    instance: String,
    path: String,
    status: Status,
    before: String,
    after: String,
    document_ids: Vec<Uuid>,
    missing: Vec<String>,
    install_prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    started_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    elapsed_ms: Option<u64>,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Report {
    scope: Scope,
    revision: Uuid,
    pub(crate) token: Option<Uuid>,
    receipt: Option<Uuid>,
    files: Vec<FileResult>,
}

#[derive(Debug)]
pub(super) struct Destination {
    path: PathBuf,
    instance: String,
    missing: Vec<String>,
}

type Resolver = fn(App, Option<&Path>) -> Result<Destination>;
fn resolve(app: App, root: Option<&Path>) -> Result<Destination> {
    change_snapshot::as_user(|| match app {
        App::Codex => codex::resolve(root),
        App::Opencode => opencode::resolve(root),
        App::Omp => omp::resolve(root),
    })
    .map_err(storage)
}

fn validate_targets(targets: &[App]) -> Result<()> {
    if targets.len() > 3 || targets.iter().collect::<BTreeSet<_>>().len() != targets.len() {
        return Err(UnsafeInput);
    }
    Ok(())
}

impl Document {
    fn text(&self) -> std::borrow::Cow<'_, str> {
        match self.condition.as_deref() {
            Some(when) => format!(
                "仅在以下条件下使用这条要求：{when}。其他任务跳过此条。\n{}",
                self.body
            )
            .into(),
            None => self.body.as_str().into(),
        }
    }

    fn validate(&self) -> Result<()> {
        validate_targets(&self.targets)?;
        match (self.usage, self.condition.as_deref()) {
            (Some(Usage::Conditional), Some(condition))
                if !condition.trim().is_empty()
                    && condition.len() <= 1024
                    && !condition
                        .chars()
                        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
                    && !privacy::sensitive(condition) => {}
            (Some(Usage::Manual), None) if self.targets.is_empty() => {}
            (None | Some(Usage::Always), None) => {}
            _ => return Err(UnsafeInput),
        }
        if self.id.is_nil()
            || self.title.trim().is_empty()
            || self.title.len() > 512
            || self.title.chars().any(char::is_control)
            || self.body.len() > 65536
            || self.body.trim().is_empty()
            || privacy::sensitive(&self.title)
            || privacy::sensitive(&self.body)
            || self.source.len() > 256
            || self.source.chars().any(char::is_control)
            || privacy::sensitive(&self.source)
            || !(self.source == "manual"
                || self.source.split_once(':').is_some_and(|(kind, id)| {
                    matches!(kind, "prompt" | "memory" | "rule" | "candidate")
                        && !id.trim().is_empty()
                }))
        {
            return Err(UnsafeInput);
        }
        block::preview_persona(
            None,
            Request::Bind {
                proposed: self.text().as_bytes(),
            },
        )
        .map_err(|_| UnsafeInput)?;
        Ok(())
    }
}

impl Workspace {
    fn persona_key(&self, scope: Scope) -> String {
        match scope {
            Scope::Personal => format!("{}/persona/v1/personal", self.tenant),
            Scope::Project => format!("{}/persona/v1/project/{}", self.tenant, self.id),
        }
    }

    // Even an empty collection needs a scope-bound revision. A stale editor
    // must not create a collection in a different project after a switch.
    fn persona_revision(&self, scope: Scope, stamp: Option<Uuid>) -> Uuid {
        let mut h = Sha256::new();
        h.update(self.persona_key(scope));
        h.update(self.scope.unwrap_or_default().as_bytes());
        h.update(stamp.unwrap_or_default().as_bytes());
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&h.finalize()[..16]);
        bytes[6] = (bytes[6] & 15) | 0x40;
        bytes[8] = (bytes[8] & 63) | 0x80;
        Uuid::from_bytes(bytes)
    }

    pub(crate) fn persona_read(&self, scope: Scope) -> Result<State> {
        if !self.active() {
            return Err(Stale);
        }
        let doc = store::read::<Library>(&self.persona_key(scope)).map_err(storage)?;
        let (last_receipt, last_published) = self.publications(scope, &doc.value.documents)?;
        Ok(State {
            scope,
            revision: self.persona_revision(scope, doc.stamp),
            documents: doc.value.documents,
            last_receipt,
            last_published,
        })
    }

    pub(crate) fn persona_save(&self, request: Save) -> Result<State> {
        let Save {
            scope,
            revision,
            documents,
        } = request;
        let key = self.persona_key(scope);
        let mut book = store::read::<Library>(&key).map_err(storage)?;
        if self.persona_revision(scope, book.stamp) != revision {
            return Err(Stale);
        }
        if documents.len() > 256
            || documents.iter().map(|d| d.body.len()).sum::<usize>() > 256 * 1024
        {
            return Err(TooLong);
        }
        let mut ids = BTreeSet::new();
        let mut next = Vec::new();
        let previous = &book.value.documents;
        for mut item in documents {
            item.validate()?;
            if !ids.insert(item.id) || book.value.retired.contains(&item.id) {
                return Err(Stale);
            }
            item.targets.sort();
            if let Some(old) = previous.iter().find(|d| d.id == item.id) {
                if item.version != old.version || item.source != old.source {
                    return Err(Stale);
                }
                if *old != item {
                    item.version = old.version.checked_add(1).ok_or(Storage)?;
                }
            } else if item.version == 0 {
                item.version = 1;
            } else {
                return Err(Stale);
            }
            next.push(item);
        }
        // Retain creation order across changes, including UI filter/sort changes.
        next.sort_by_key(|d| {
            previous
                .iter()
                .position(|old| old.id == d.id)
                .unwrap_or(usize::MAX)
        });
        if previous == &next {
            return self.persona_read(scope);
        }
        book.value
            .retired
            .extend(previous.iter().map(|d| d.id).filter(|id| !ids.contains(id)));
        book.value.documents = next;
        self.anchor()?;
        let stamp =
            store::write(&key, book.stamp, &book.value, || self.active()).map_err(storage)?;
        let saved = self.persona_read(scope)?;
        if saved.revision != self.persona_revision(scope, Some(stamp))
            || saved.documents != book.value.documents
        {
            return Err(PendingVerification);
        }
        Ok(saved)
    }
}

pub(crate) struct Plan {
    token: Uuid,
    expires: Instant,
    scope: Scope,
    revision: Uuid,
    root: Option<PathBuf>,
    targets: Vec<App>,
    files: Vec<projection::Prepared>,
}
impl Plan {
    pub(crate) fn verify(&self, token: Uuid) -> Result<()> {
        if self.token != token {
            return Err(Stale);
        }
        if Instant::now() > self.expires {
            return Err(Expired);
        }
        Ok(())
    }
}
