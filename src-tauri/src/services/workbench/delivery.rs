use super::*;
use crate::database::dao::delivery::Journal;
use crate::services::delivery_contract::{
    graph::{Artifact, RevisionRef},
    Action, ActionKind, Capabilities, DeliveryAdapter, DeliveryError, DeliveryService, Evidence,
    Inspection, Proof, Receipt, ReceiptAuthority, TargetLock, TargetVersion, VersionKind,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Instant;
use tokio::runtime::Handle;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Submission {
    pub request_id: Uuid,
    pub prompt_text: String,
    pub source_revision: String,
    pub explicit_user_dispatch: bool,
    pub context: Option<context::Approval>,
    pub interactive_at_ms: u64,
    pub environment: Environment,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Completed {
    status: String,
    pub output_text: String,
    model_used: String,
    billing_disclosure: String,
    delivered_at_ms: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Event {
    RealTaskConfirmed,
}
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Environment {
    Ready,
    MissingAccount,
    NotInstalled,
    Offline,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Metric {
    r#type: Event,
    request_id: Uuid,
    environment: Environment,
    interactive_at_ms: u64,
    confirmed_at_ms: u64,
}

#[derive(Serialize, Deserialize)]
struct Record {
    action: Action,
    rewrite: bool,
    started: u64,
    result: Option<Completed>,
    error: Option<RewriteError>,
    #[serde(default)]
    started_from: Option<Start>,
    // Only the most recent, still unconfirmed completion. A new rejection
    // carries that same id forward, so recovery never traverses a chain.
    #[serde(default)]
    previous_review: Option<Uuid>,
    #[serde(default)]
    method: Option<methods::host::Pin>,
}
#[derive(Serialize, Deserialize)]
struct Start {
    interactive_at_ms: u64,
    environment: Environment,
    model_label: String,
    billing_source: String,
    billing_disclosure: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewState {
    request_id: Uuid,
    interactive_at_ms: u64,
    environment: Environment,
    agent_id: &'static str,
    model_label: String,
    billing_source: String,
    billing_disclosure: String,
    completed: Option<Completed>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Acknowledge {
    pub request_id: Uuid,
    pub explicit_user_review: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Acknowledged {
    request_id: Uuid,
    acknowledged: bool,
}
fn existing_journal() -> Option<Journal> {
    let root = crate::config::get_app_config_dir();
    if !root.join("delivery-v1.installed").is_file() {
        return None;
    }
    Journal::open(&root).ok()
}
impl Record {
    /// An encrypted terminal artifact may be durable just before the journal
    /// acknowledgement. Require the matching durable claim, never recreate it.
    fn observed(&self, journal: Option<&Journal>) -> Option<Receipt> {
        let journal = journal?;
        let receipt = journal.read(&self.action).ok()??;
        let valid = self.result.as_ref().is_some_and(|r| {
            r.status == "completed"
                && !r.output_text.trim().is_empty()
                && r.output_text.len() <= 65536
                && !r.output_text.contains('\0')
                && (!self.rewrite || !r.output_text.replace("\r\n", "\n").contains('\r'))
        });
        match receipt {
            Receipt::Completed if valid => Some(Receipt::Completed),
            Receipt::Failed if self.error.is_some() => Some(Receipt::Failed),
            Receipt::OutcomeUnknown | Receipt::Delivered
                if journal.can_query(&self.action).ok()? =>
            {
                if valid {
                    Some(Receipt::Completed)
                } else if self.error.is_some() && receipt == Receipt::OutcomeUnknown {
                    Some(Receipt::Failed)
                } else {
                    Some(receipt)
                }
            }
            _ => None,
        }
    }
    fn proof(&self) -> Proof {
        if self.result.is_some() {
            Proof::TerminalArtifact(self.action.idempotency_key)
        } else if self.error.is_some() {
            Proof::Rejected
        } else {
            Proof::Unknown
        }
    }
}

impl Workspace {
    fn entry(&self, id: Uuid) -> String {
        self.key(&format!("tasks/{id}"))
    }
    fn record(&self, action: &Action) -> Result<Record> {
        let entry =
            store::read::<Option<Record>>(&self.entry(action.idempotency_key)).map_err(storage)?;
        entry.value.filter(|r| r.action == *action).ok_or(Storage)
    }
    fn service(&self, action: &Action) -> Result<DeliveryService> {
        DeliveryService::open(Box::new(Authority(self.clone(), action.clone())))
            .map_err(|_| Storage)
    }
    // Only an authenticated local task record may supply the original
    // outcome. Reading this path never resolves a provider or starts a send.
    pub(crate) fn lookup(
        &self,
        id: Uuid,
        rewrite_version: Option<u64>,
    ) -> Result<Option<Completed>> {
        if id.get_version_num() != 4 || !self.active() {
            return Err(Stale);
        }
        let Some(record) = store::read::<Option<Record>>(&self.entry(id))
            .map_err(storage)?
            .value
        else {
            return Ok(None);
        };
        if record.action.project_id != self.id
            || record.action.idempotency_key != id
            || record.action.kind != ActionKind::Task
            || record.rewrite != rewrite_version.is_some()
            || rewrite_version.is_some_and(|v| record.action.draft_revision.get() != v)
        {
            return Err(Stale);
        }
        if record.observed(existing_journal().as_ref()) != Some(Receipt::Completed) {
            return Ok(None);
        }
        Ok(record.result)
    }

    // A completed provider call alone does not mean the user accepted the result.
    pub(super) fn confirmed_result(&self, id: Uuid) -> Result<zeroize::Zeroizing<String>> {
        let result = self.lookup(id, None)?.ok_or(Stale)?;
        let output = zeroize::Zeroizing::new(result.output_text);
        let metric = store::read::<Option<Metric>>(&self.key(&format!("confirmed/{id}")))
            .map_err(storage)?
            .value
            .ok_or(Stale)?;
        if metric.request_id != id
            || metric.environment != Environment::Ready
            || metric.interactive_at_ms == 0
            || metric.interactive_at_ms > result.delivered_at_ms
            || metric.confirmed_at_ms < result.delivered_at_ms
            || metric.confirmed_at_ms > now().saturating_add(1000)
            || !self.is_current_result(id)?
        {
            return Err(Stale);
        }
        Ok(output)
    }

    fn review_head(&self) -> Result<store::Document<Option<Uuid>>> {
        store::read(&self.key("review-head")).map_err(storage)
    }

    fn read_review(&self, id: Uuid) -> Result<Option<ReviewState>> {
        if !self.active() {
            return Err(Stale);
        }
        let record = store::read::<Option<Record>>(&self.entry(id))
            .map_err(storage)?
            .value
            .ok_or(Storage)?;
        if record.action.project_id != self.id
            || record.action.idempotency_key != id
            || record.rewrite
            || record.action.kind != ActionKind::Task
        {
            return Err(Storage);
        }
        let manual = store::read::<Option<Uuid>>(&self.reviewed_key(id))
            .map_err(storage)?
            .value;
        if let Some(mark) = manual {
            return if mark == id { Ok(None) } else { Err(Storage) };
        }
        let confirmed = store::read::<Option<Metric>>(&self.key(&format!("confirmed/{id}")))
            .map_err(storage)?
            .value;
        if let Some(metric) = confirmed {
            return if metric.request_id == id {
                Ok(None)
            } else {
                Err(Storage)
            };
        }
        let completed = match record.observed(existing_journal().as_ref()) {
            Some(Receipt::Failed) => return Ok(None),
            Some(Receipt::Completed) => record.result,
            _ => None,
        };
        let start = record.started_from.ok_or(Storage)?;
        Ok(Some(ReviewState {
            request_id: id,
            interactive_at_ms: start.interactive_at_ms,
            environment: start.environment,
            agent_id: "codex",
            model_label: start.model_label,
            billing_source: start.billing_source,
            billing_disclosure: start.billing_disclosure,
            completed,
        }))
    }

    // Both review and draft recovery follow just the recorded fallback. A new
    // successful task or a task with an unknown outcome supersedes the old one.
    fn is_current_result(&self, id: Uuid) -> Result<bool> {
        let Some(head) = self.review_head()?.value else {
            return Ok(false);
        };
        Ok(head == id || self.fallback_review_id(head)? == Some(id))
    }

    fn fallback_review_id(&self, id: Uuid) -> Result<Option<Uuid>> {
        let record = store::read::<Option<Record>>(&self.entry(id))
            .map_err(storage)?
            .value
            .ok_or(Storage)?;
        if record.action.project_id != self.id
            || record.action.idempotency_key != id
            || record.rewrite
            || record.action.kind != ActionKind::Task
        {
            return Err(Storage);
        }
        if record.observed(existing_journal().as_ref()) != Some(Receipt::Failed)
            && store::read::<Option<Uuid>>(&self.reviewed_key(id))
                .map_err(storage)?
                .value
                != Some(id)
        {
            return Ok(None);
        }
        let Some(previous) = record.previous_review else {
            return Ok(None);
        };
        if previous == id {
            return Err(Storage);
        }
        Ok(Some(previous))
    }

    fn pending_review(&self, id: Uuid) -> Result<Option<ReviewState>> {
        if let Some(current) = self.read_review(id)? {
            return Ok(Some(current));
        }
        let Some(previous) = self.fallback_review_id(id)? else {
            return Ok(None);
        };
        // The fallback must have independent proof of a complete result. Do
        // not convert a missing acknowledgement to a successful delivery.
        let recovered = self.read_review(previous)?;
        if recovered.as_ref().is_some_and(|r| r.completed.is_none()) {
            return Err(PendingVerification);
        }
        Ok(recovered)
    }
    pub(crate) fn review(&self) -> Result<Option<ReviewState>> {
        match self.review_head()?.value {
            Some(id) => self.pending_review(id),
            None => Ok(None),
        }
    }

    pub(super) fn reviewed_key(&self, id: Uuid) -> String {
        self.key(&format!("reviewed/{id}"))
    }

    pub(crate) fn acknowledge(&self, req: Acknowledge) -> Result<Acknowledged> {
        let id = req.request_id;
        if !req.explicit_user_review || self.review_head()?.value != Some(id) {
            return Err(Stale);
        }
        let key = self.reviewed_key(id);
        if store::read::<Option<Uuid>>(&key).map_err(storage)?.value != Some(id) {
            let pending = self.read_review(id)?.ok_or(Stale)?;
            if pending.completed.is_some() {
                return Err(Stale);
            }
            store::write(&key, None, &Some(id), || self.active()).map_err(storage)?;
        }
        if self.read_review(id)?.is_some() {
            return Err(Storage);
        }
        Ok(Acknowledged {
            request_id: id,
            acknowledged: true,
        })
    }

    pub(crate) fn submit(&self, f: Focus, req: Submission) -> Result<Completed> {
        if req
            .context
            .as_ref()
            .is_some_and(|a| a.run_token.is_some() != a.method.is_some())
            || !req.explicit_user_dispatch
            || req.interactive_at_ms == 0
            || req.interactive_at_ms > now()
            || req.environment != Environment::Ready
        {
            return Err(UnsafeInput);
        }
        self.send(
            f,
            req.request_id,
            NonZeroU64::MIN,
            req.prompt_text,
            req.source_revision,
            Some((req.interactive_at_ms, req.context)),
        )
    }
    pub(super) fn send(
        &self,
        f: Focus,
        id: Uuid,
        version: NonZeroU64,
        text: String,
        revision: String,
        task: Option<(u64, Option<context::Approval>)>,
    ) -> Result<Completed> {
        let rewrite = task.is_none();
        let (interactive_at, approval) = match task {
            Some((at, decision)) => (Some(at), decision),
            None => (None, None),
        };
        if privacy::sensitive(&text)
            || id.get_version_num() != 4
            || text.trim().is_empty()
            || text.contains('\0')
        {
            return Err(UnsafeInput);
        }
        if text.len() > 65536 {
            return Err(TooLong);
        }
        if !current(&f) {
            return Err(NotFocused);
        }
        let src = self.source()?.ok_or(Unavailable)?;
        if src.revision != revision {
            return Err(SourceChanged);
        }
        let grant_digest = Sha256::digest(
            serde_json::to_vec(&(self.id, id, version, rewrite, &revision, &text, &approval))
                .map_err(|_| Storage)?,
        )
        .into();
        // The original target lock is immutable, including when a caller
        // reopens the view and checks an existing request after focus changed.
        let key = self.entry(id);
        let action = match store::read::<Option<Record>>(&key).map_err(storage)?.value {
            Some(existing) => {
                if existing.action.grant_digest != grant_digest {
                    return Err(Stale);
                }
                let action = existing.action;
                let mut service = self.service(&action)?;
                let state = service
                    .query_receipt(&Observer(self.clone()), &action)
                    .map_err(|_| PendingVerification)?;
                return self.result(&action, state);
            }
            None => Action {
                project_id: self.id,
                target_lock: TargetLock {
                    instance_id: self.id,
                    version_kind: VersionKind::WindowFocus,
                    revision: NonZeroU64::new(f.epoch),
                    adapter_version: "1.0.0".into(),
                },
                draft_id: id,
                draft_revision: version,
                grant_digest,
                idempotency_key: id,
                kind: ActionKind::Task,
            },
        };
        let mut previous_review = None;
        let head = if interactive_at.is_some() {
            // A changed decision is rejected before recording a new request.
            self.instructions(&text, &revision, approval.as_ref())?;
            let head = self.review_head()?;
            if let Some(prior) = head.value {
                if let Some(pending) = self.pending_review(prior)? {
                    if pending.completed.is_none() {
                        return Err(Stale);
                    }
                    previous_review = Some(pending.request_id);
                }
            }
            Some(head)
        } else {
            None
        };
        let started_from = interactive_at.map(|interactive_at_ms| Start {
            interactive_at_ms,
            environment: Environment::Ready,
            model_label: src.model_id.clone(),
            billing_source: src.billing_source.to_owned(),
            billing_disclosure: src.billing_disclosure.clone(),
        });
        let mut service = self.service(&action)?;
        let method = approval.as_ref().and_then(|a| a.method);
        let mut adapter = Adapter {
            ctx: self.clone(),
            focus: f,
            action: action.clone(),
            text: Arc::new(text),
            revision,
            billing: src.billing_disclosure,
            rewrite,
            approval,
            runtime: Handle::try_current().map_err(|_| Unavailable)?,
        };
        let prepared = service
            .prepare(&adapter, &action)
            .map_err(|_| SourceChanged)?;
        self.anchor()?;
        let record = Record {
            action: action.clone(),
            rewrite,
            started: now(),
            result: None,
            error: None,
            started_from,
            previous_review,
            method,
        };
        let valid = || current(&adapter.focus) && self.active();
        if let Some(head) = head {
            store::write_pair(
                (&key, None, &Some(record)),
                (&self.key("review-head"), head.stamp, &Some(id)),
                valid,
            )
            .map_err(storage)?;
        } else {
            store::write(&key, None, &Some(record), valid).map_err(storage)?;
        }
        let state = service
            .deliver(&mut adapter, prepared)
            .map_err(|_| PendingVerification)?;
        self.result(&action, state)
    }
    fn result(&self, action: &Action, state: Receipt) -> Result<Completed> {
        let record = self.record(action).map_err(|_| PendingVerification)?;
        match state {
            Receipt::Completed => record.result.ok_or(PendingVerification),
            Receipt::Failed => Err(record.error.unwrap_or(Failed)),
            _ => Err(PendingVerification),
        }
    }
    pub(crate) fn confirm(&self, metric: Metric) -> Result<()> {
        let id = metric.request_id;
        let record = store::read::<Option<Record>>(&self.entry(id))
            .map_err(storage)?
            .value
            .ok_or(Stale)?;
        if record.rewrite
            || record.action.idempotency_key != id
            || record.action.project_id != self.id
        {
            return Err(Stale);
        }
        let Some(ref completed) = record.result else {
            return Err(PendingVerification);
        };
        if record.started_from.as_ref().is_some_and(|s| {
            s.environment != metric.environment || s.interactive_at_ms != metric.interactive_at_ms
        }) || metric.interactive_at_ms == 0
            || metric.interactive_at_ms > record.started
            || metric.confirmed_at_ms < completed.delivered_at_ms
            || metric.confirmed_at_ms > now() + 1000
        {
            return Err(Stale);
        }
        let mut service = self.service(&record.action)?;
        if service.query_receipt(&Observer(self.clone()), &record.action) != Ok(Receipt::Completed)
        {
            return Err(PendingVerification);
        }
        // One encrypted, metadata-only event per real action. No prompt or result.
        let key = self.key(&format!("confirmed/{id}"));
        if store::read::<Option<Metric>>(&key)
            .map_err(storage)?
            .value
            .is_some()
        {
            return Ok(());
        }
        let book = if let Some(pin) = record.method {
            let mut book = self.book()?;
            pin.record(&mut book.value, id, metric.confirmed_at_ms)?;
            Some(book)
        } else {
            None
        };
        // Pre-upgrade records without an original task start still keep their
        // normal receipt, but cannot establish a first-use observation.
        let first_use = if record.started_from.is_some() {
            self.first_use_confirmation(record.started, metric.confirmed_at_ms)?
        } else {
            None
        };
        let methods_key = self.methods_key();
        let sample_key = self.first_use_key();
        let stamp = store::write_with_related(
            (&key, None, &Some(metric)),
            book.as_ref()
                .map(|b| (methods_key.as_str(), b.stamp, &b.value)),
            first_use
                .as_ref()
                .map(|s| (sample_key.as_str(), s.stamp, &s.value)),
            || self.active(),
        )
        .map_err(storage)?;
        let saved = store::read::<Option<Metric>>(&key).map_err(|_| PendingVerification)?;
        if saved.stamp != Some(stamp) || saved.value.is_none_or(|m| m.request_id != id) {
            return Err(PendingVerification);
        }
        Ok(())
    }
}

struct Authority(Workspace, Action);
impl ReceiptAuthority for Authority {
    fn authorize_read(&self, action: &Action) -> std::result::Result<(), DeliveryError> {
        if self.1 == *action && self.0.active() && self.0.record(action).is_ok() {
            Ok(())
        } else {
            Err(DeliveryError::Revoked)
        }
    }
    fn artifact(&self, id: Uuid) -> Option<Artifact> {
        if id != self.1.idempotency_key || !self.0.active() {
            return None;
        }
        let record = self.0.record(&self.1).ok()?;
        let output = record.result?.output_text;
        if output.trim().is_empty() {
            return None;
        }
        Some(Artifact {
            artifact: RevisionRef {
                id,
                revision: NonZeroU64::MIN,
            },
            project_id: self.1.project_id,
            source_action: id,
            location_ref: id,
            content_digest: Sha256::digest(output.as_bytes()).into(),
            verified: true,
        })
    }
    fn consume_user_confirmation(&mut self, _: &Action) -> bool {
        false
    }
}

// History lookups hold neither a request body nor a credential. They cannot
// recreate a delivery, even if the original request ended abruptly.
#[derive(Clone)]
struct Observer(Workspace);
impl DeliveryAdapter for Observer {
    fn inspect(&self, _: &Action) -> std::result::Result<Inspection, DeliveryError> {
        Err(DeliveryError::Unsupported)
    }
    fn prepare(&self, _: &Action) -> std::result::Result<(), DeliveryError> {
        Err(DeliveryError::Unsupported)
    }
    fn deliver(&mut self, a: &Action, _: Instant) -> Evidence {
        Evidence {
            action: a.clone(),
            proof: Proof::Unknown,
        }
    }
    fn query_receipt(&self, a: &Action) -> Option<Evidence> {
        Some(Evidence {
            action: a.clone(),
            proof: self.0.record(a).ok()?.proof(),
        })
    }
}

#[derive(Clone)]
struct Adapter {
    ctx: Workspace,
    focus: Focus,
    action: Action,
    text: Arc<String>,
    revision: String,
    billing: String,
    rewrite: bool,
    approval: Option<context::Approval>,
    runtime: Handle,
}
impl DeliveryAdapter for Adapter {
    fn inspect(&self, a: &Action) -> std::result::Result<Inspection, DeliveryError> {
        self.prepare(a)?;
        Ok(Inspection {
            current: self.action.clone(),
            capabilities: Capabilities {
                can_send: true,
                has_receipt: true,
                can_cancel: false,
                supports_dedup: true,
                target_version: TargetVersion {
                    kind: VersionKind::WindowFocus,
                    min_supported_version: Some("1.0.0".into()),
                },
            },
        })
    }
    fn prepare(&self, a: &Action) -> std::result::Result<(), DeliveryError> {
        if a != &self.action || !current(&self.focus) || !self.ctx.active() {
            return Err(DeliveryError::Revoked);
        }
        Ok(())
    }
    fn deliver(&mut self, a: &Action, deadline: Instant) -> Evidence {
        let unknown = Evidence {
            action: a.clone(),
            proof: Proof::Unknown,
        };
        let key = self.ctx.entry(a.idempotency_key);
        let Ok(doc) = store::read::<Option<Record>>(&key) else {
            return unknown;
        };
        let Some(mut record) = doc.value else {
            return unknown;
        };
        if record.action != *a || record.proof() != Proof::Unknown {
            return unknown;
        }
        let result = self.runtime.block_on(self.ctx.call(
            &self.focus,
            &self.revision,
            &self.text,
            self.rewrite,
            self.approval.as_ref(),
            deadline,
        ));
        match result {
            Ok((output_text, model_used)) => {
                record.result = Some(Completed {
                    status: "completed".into(),
                    output_text,
                    model_used,
                    billing_disclosure: self.billing.clone(),
                    delivered_at_ms: now(),
                })
            }
            Err(PendingVerification | InvalidResult) => return unknown,
            Err(e) => record.error = Some(e),
        }
        if store::write(&key, doc.stamp, &Some(record), || self.ctx.active()).is_err() {
            return unknown;
        }
        self.query_receipt(a).unwrap_or(unknown)
    }
    fn query_receipt(&self, a: &Action) -> Option<Evidence> {
        Observer(self.ctx.clone()).query_receipt(a)
    }
}

impl Workspace {
    pub(super) fn outcomes(&self) -> Result<Vec<projects::Outcome>> {
        let rows = store::scan::<Record>(&self.key("tasks/")).map_err(storage)?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let mut reviewed = std::collections::BTreeSet::new();
        for (id, _, mark) in store::scan::<Uuid>(&self.key("reviewed/")).map_err(storage)? {
            if id != mark {
                return Err(Storage);
            }
            reviewed.insert(id);
        }
        let journal = existing_journal();
        rows.into_iter()
            .map(|(id, stamp, record)| {
                if record.action.idempotency_key != id
                    || record.action.project_id != self.id
                    || record.action.kind != ActionKind::Task
                {
                    return Err(Storage);
                }
                let proof = record.observed(journal.as_ref());
                let completed = proof == Some(Receipt::Completed);
                let failed = proof == Some(Receipt::Failed);
                let at = record
                    .result
                    .as_ref()
                    .map_or(record.started, |r| r.delivered_at_ms);
                Ok(projects::Outcome {
                    id,
                    stamp,
                    rewrite: record.rewrite,
                    completed,
                    failed,
                    reviewed: reviewed.contains(&id),
                    at,
                })
            })
            .collect()
    }
    pub(super) fn outcome_text(&self, id: Uuid, stamp: Uuid) -> Result<String> {
        let doc = store::read::<Option<Record>>(&self.entry(id)).map_err(storage)?;
        if doc.stamp != Some(stamp) {
            return Err(Stale);
        }
        let record = doc.value.ok_or(Stale)?;
        if record.action.idempotency_key != id || record.action.project_id != self.id {
            return Err(Stale);
        }
        Ok(record.result.ok_or(PendingVerification)?.output_text)
    }
}
