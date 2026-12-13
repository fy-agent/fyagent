//! One-use preview tickets never contain user text. A receipt links only the
//! immutable revision chosen at dispatch, independently of later edits.
use super::super::*;
use super::{Book, Change, Error, MAX_PACKAGE_BYTES};

mod binding;
use crate::config::{self, ExportDestination};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pin {
    id: Uuid,
    revision: u32,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields, rename_all_fields = "camelCase")]
pub(crate) enum PreviewRequest {
    Render {
        id: Uuid,
        revision: u32,
        values: BTreeMap<String, String>,
        sample: bool,
    },
    FromResult {
        op: DraftOp,
        request_id: Uuid,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DraftOp {
    DraftFromResult,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExportRequest {
    pub token: Uuid,
}

#[derive(PartialEq, Eq)]
enum Intent {
    Run,
    Export,
}

struct Ticket {
    intent: Intent,
    scope: Option<Uuid>,
    tenant: Uuid,
    project: Uuid,
    pin: Pin,
    epoch: u64,
    digest: [u8; 32],
    created: Instant,
}

#[derive(Default)]
pub(crate) struct Tickets(BTreeMap<Uuid, Ticket>);

fn translate(e: Error) -> RewriteError {
    match e {
        Error::Stale => Stale,
        Error::TooLong => TooLong,
        Error::Unsafe | Error::Invalid => UnsafeInput,
    }
}

impl Workspace {
    pub(in crate::services::workbench) fn methods_key(&self) -> String {
        format!("{}/personal/methods", self.tenant)
    }
    pub(in crate::services::workbench) fn book(&self) -> Result<store::Document<Book>> {
        store::read(&self.methods_key()).map_err(storage)
    }
    pub(crate) fn methods_view(&self) -> Result<Value> {
        Ok(self.bound_methods_view(&self.book()?.value))
    }
    fn edit_methods(
        &self,
        f: Focus,
        edit: impl FnOnce(&mut Book) -> std::result::Result<(), Error>,
    ) -> Result<Value> {
        let mut doc = self.book()?;
        edit(&mut doc.value).map_err(translate)?;
        if !current(&f) {
            return Err(NotFocused);
        }
        self.anchor()?;
        let stamp = store::write(&self.methods_key(), doc.stamp, &doc.value, || {
            self.active() && current(&f)
        })
        .map_err(storage)?;
        let doc = self.book().map_err(|_| PendingVerification)?;
        if doc.stamp != Some(stamp) {
            return Err(PendingVerification);
        }
        Ok(self.bound_methods_view(&doc.value))
    }
    pub(crate) fn update_methods(&self, f: Focus, change: Change) -> Result<Value> {
        self.edit_methods(f, |book| self.apply_method_change(book, change))
    }
    fn grant_method(
        &self,
        host: &Host,
        f: Focus,
        intent: Intent,
        pin: Pin,
        content: &[u8],
    ) -> Result<Uuid> {
        let mut tickets = host.method_tickets.lock().map_err(|_| Storage)?;
        if !current(&f) || !self.active() {
            return Err(NotFocused);
        }
        tickets
            .0
            .retain(|_, t| t.epoch == f.epoch && t.created.elapsed() < Duration::from_secs(300));
        while tickets.0.len() >= 32 {
            let oldest = tickets
                .0
                .iter()
                .min_by_key(|(_, t)| t.created)
                .map(|(id, _)| *id)
                .ok_or(Storage)?;
            tickets.0.remove(&oldest);
        }
        let token = Uuid::new_v4();
        tickets.0.insert(
            token,
            Ticket {
                intent,
                scope: self.scope,
                tenant: self.tenant,
                project: self.id,
                pin,
                epoch: f.epoch,
                digest: Sha256::digest(content).into(),
                created: Instant::now(),
            },
        );
        Ok(token)
    }
    fn take_method(&self, host: &Host, token: Uuid, intent: Intent) -> Result<Ticket> {
        let t = host
            .method_tickets
            .lock()
            .map_err(|_| Storage)?
            .0
            .remove(&token)
            .ok_or(Stale)?;
        if t.intent != intent
            || t.scope != self.scope
            || t.tenant != self.tenant
            || t.project != self.id
            || t.epoch != current_epoch()
            || t.created.elapsed() >= Duration::from_secs(300)
            || !self.active()
        {
            return Err(Stale);
        }
        Ok(t)
    }
    pub(crate) fn preview_method(
        &self,
        host: &Host,
        f: Focus,
        req: PreviewRequest,
    ) -> Result<Value> {
        let (id, revision, values, sample) = match req {
            PreviewRequest::Render {
                id,
                revision,
                values,
                sample,
            } => (id, revision, values, sample),
            PreviewRequest::FromResult {
                op: DraftOp::DraftFromResult,
                request_id,
            } => {
                if !current(&f) || !self.active() {
                    return Err(NotFocused);
                }
                let output = self.confirmed_result(request_id)?;
                let content = super::draft::from_result(&output).map_err(translate)?;
                if !current(&f) || !self.active() {
                    return Err(NotFocused);
                }
                return Ok(json!({"scope":self.scope, "requestId":request_id, "content":content}));
            }
        };
        let book = self.book()?.value;
        let mut p = book
            .preview(id, revision, &values, sample)
            .map_err(translate)?;
        // Samples expose no references, but should still report expired bindings.
        p.requires_rebind |= !p.capability_lock_refs.is_empty()
            || ((sample || !p.context_refs.is_empty())
                && self
                    .check_method_binding(&book, Pin { id, revision }, None)
                    .is_err());
        let token = if sample || p.requires_rebind {
            None
        } else {
            Some(self.grant_method(
                host,
                f,
                Intent::Run,
                Pin { id, revision },
                p.text.as_bytes(),
            )?)
        };
        let mut result = serde_json::to_value(p).map_err(|_| Storage)?;
        result["scope"] = json!(self.scope);
        result["runToken"] = json!(token);
        Ok(result)
    }
    pub(crate) fn pin_method(&self, host: &Host, req: &mut Submission) -> Result<()> {
        if let Some(approval) = &mut req.context {
            if let Some(token) = approval.run_token {
                let t = self.take_method(host, token, Intent::Run)?;
                if <[u8; 32]>::from(Sha256::digest(req.prompt_text.as_bytes())) != t.digest {
                    return Err(Stale);
                }
                approval.method = Some(t.pin);
            }
        }
        Ok(())
    }

    fn package(&self, pin: Pin) -> Result<Vec<u8>> {
        self.book()?
            .value
            .export(pin.id, pin.revision)
            .map_err(translate)
    }
    pub(crate) fn preview_export(&self, host: &Host, f: Focus, pin: Pin) -> Result<Value> {
        let content = String::from_utf8(self.package(pin)?).map_err(|_| Storage)?;
        let token = self.grant_method(host, f, Intent::Export, pin, content.as_bytes())?;
        Ok(
            json!({"scope":self.scope,"id":pin.id,"revision":pin.revision,"token":token,"content":content}),
        )
    }
    pub(crate) fn export_method(
        &self,
        host: &Host,
        req: ExportRequest,
        select: impl FnOnce() -> Result<Option<std::path::PathBuf>>,
    ) -> Result<Value> {
        let token = req.token;
        let t = self.take_method(host, token, Intent::Export)?;
        let Some(path) = select()? else {
            return Ok(json!({"scope":self.scope,"token":token,"status":"cancelled"}));
        };
        check_extension(&path)?;
        let bytes = self.package(t.pin)?;
        if <[u8; 32]>::from(Sha256::digest(&bytes)) != t.digest || !self.active() {
            return Err(Stale);
        }
        crate::services::change_snapshot::as_user(|| {
            Ok((|| -> Result<()> {
                let dest = ExportDestination::capture(&path, true).map_err(|_| Storage)?;
                dest.publish(&bytes).map_err(|e| match e {
                    config::ExportFailure::Unknown => PendingVerification,
                    _ => Storage,
                })?;
                if config::read_user_file_limited(&path, MAX_PACKAGE_BYTES as u64)
                    .map_err(|_| PendingVerification)?
                    .as_deref()
                    != Some(bytes.as_slice())
                {
                    return Err(PendingVerification);
                }
                Ok(())
            })())
        })
        .map_err(storage)??;
        Ok(json!({"scope":self.scope,"token":token,"status":"exported"}))
    }
    pub(crate) fn import_method(&self, f: Focus, path: &Path) -> Result<Value> {
        check_extension(path)?;
        let bytes = crate::services::change_snapshot::as_user(|| {
            config::read_user_file_limited(path, MAX_PACKAGE_BYTES as u64)
        })
        .map_err(|_| UnsafeInput)?
        .ok_or(UnsafeInput)?;
        self.edit_methods(f, |book| book.import(&bytes, Uuid::new_v4(), now()))
    }
}

fn check_extension(path: &Path) -> Result<()> {
    if !path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("json"))
    {
        return Err(UnsafeInput);
    }
    Ok(())
}

impl Pin {
    pub(in crate::services::workbench) fn record(
        self,
        book: &mut Book,
        run: Uuid,
        at: u64,
    ) -> Result<()> {
        book.record_verified(self.id, self.revision, run, at, false)
            .map_err(translate)
    }
}
