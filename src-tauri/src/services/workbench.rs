//! Private desktop authoring. Only an explicit submit/generate can reach a
//! transport. An interrupted delivery leaves the durable pending marker intact.
pub(crate) mod catalog;
pub(crate) mod context;
mod delivery;
mod draft;
mod first_use;
pub(crate) mod handoff;
pub(crate) mod memory;
pub(crate) mod methods;
pub(crate) mod palette;
pub(crate) mod persona;
mod privacy;
pub(crate) mod projects;
mod source;
pub(crate) mod team;
#[cfg(test)]
mod tests;

use super::{change_snapshot::workbench as store, selection_rewrite::*};
use crate::{database::Database, error::AppError};
use std::{
    num::NonZeroU64,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};
use uuid::Uuid;
use RewriteError::*;

pub(crate) use delivery::{Acknowledge, Acknowledged, Completed, Metric, ReviewState, Submission};
#[cfg(test)]
use draft::FirstDraft;
pub(crate) use draft::{ClearDraft, DraftView, SaveDraft};
pub(crate) use first_use::{FirstUseObservation, FirstUseSample};
pub(crate) use source::Summary;
pub(crate) type Result<T> = std::result::Result<T, RewriteError>;
static EPOCH: AtomicU64 = AtomicU64::new(1);

pub(crate) fn current_epoch() -> u64 {
    EPOCH.load(Ordering::SeqCst)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Lookup {
    pub request_id: Uuid,
}

pub(crate) fn focus_changed() {
    EPOCH.fetch_add(1, Ordering::SeqCst);
    palette::clear();
}

#[cfg(target_os = "macos")]
fn clipboard_sequence() -> Option<u64> {
    // Read only the counter, never pasteboard types or contents.
    objc2::rc::autoreleasepool(|_| {
        // SAFETY: both selectors take no arguments. The pasteboard is retained
        // within this pool and never transferred across threads.
        let count = unsafe { objc2_app_kit::NSPasteboard::generalPasteboard().changeCount() };
        u64::try_from(count).ok()
    })
}
#[cfg(target_os = "windows")]
fn clipboard_sequence() -> Option<u64> {
    #[link(name = "user32")]
    extern "system" {
        fn GetClipboardSequenceNumber() -> u32;
    }
    // SAFETY: reads a change counter only. Zero indicates no read permission.
    let count = unsafe { GetClipboardSequenceNumber() };
    (count != 0).then_some(u64::from(count))
}

pub(crate) fn focus(window: &tauri::Window, selection: bool) -> Result<Focus> {
    if window.label() != "main" {
        return Err(UnsafeInput);
    }
    let epoch = EPOCH.load(Ordering::SeqCst);
    if !window.is_visible().unwrap_or(false) || !window.is_focused().unwrap_or(false) {
        return Err(NotFocused);
    }
    let window_id = if selection {
        format!("main/{}", clipboard_sequence().ok_or(UnsafeInput)?)
    } else {
        "main".into()
    };
    let focus = Focus {
        window_id,
        epoch,
        focused: true,
        safe_input: true,
    };
    if !current(&focus) {
        return Err(NotFocused);
    }
    Ok(focus)
}

fn current(focus: &Focus) -> bool {
    focus.focused
        && focus.safe_input
        && (focus.window_id == "main"
            || clipboard_sequence().is_some_and(|n| focus.window_id == format!("main/{n}")))
        && EPOCH.load(Ordering::SeqCst) == focus.epoch
}

fn storage(e: AppError) -> RewriteError {
    match e {
        AppError::Conflict(_) => Stale,
        _ => Storage,
    }
}

fn now() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}

#[derive(Clone)]
pub(crate) struct Workspace {
    db: Arc<Database>,
    tenant: Uuid,
    route: Uuid,
    id: Uuid,
    scope: Option<Uuid>,
}
impl Workspace {
    pub(crate) fn open(db: Arc<Database>) -> Result<Self> {
        let route =
            Uuid::parse_str(&db.route_incarnation().map_err(storage)?).map_err(|_| Storage)?;
        if route.is_nil() {
            return Err(Storage);
        }
        // This identity belongs to the local encrypted profile. Business
        // database replacement rotates dispatch scope, never the profile.
        // Before the first explicit write this is a read-only preview.
        let tenant = store::read::<Option<Uuid>>(&Self::profile_key())
            .map_err(storage)?
            .value
            .unwrap_or(route);
        if tenant.is_nil() {
            return Err(Storage);
        }
        let catalog = projects::load(tenant)?;
        let scope = Some(Self::scope_id(route, catalog.value.epoch));
        Ok(Self {
            db,
            tenant,
            route,
            id: catalog.value.selected,
            scope,
        })
    }
    fn profile_key() -> String {
        #[cfg(not(test))]
        {
            "workbench-profile-v1".into()
        }
        #[cfg(test)]
        {
            // Unit tests share one synthetic snapshot database, but own a
            // distinct test profile for each temporary application home.
            use sha2::{Digest, Sha256};
            format!(
                "profile-{:x}",
                Sha256::digest(crate::config::get_home_dir().as_os_str().as_encoded_bytes())
            )
        }
    }
    fn scope_id(route: Uuid, epoch: Option<Uuid>) -> Uuid {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(b"workbench-scope-v1");
        h.update(route.as_bytes());
        h.update(epoch.unwrap_or_default().as_bytes());
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&h.finalize()[..16]);
        bytes[6] = (bytes[6] & 0x0f) | 0x80;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        Uuid::from_bytes(bytes)
    }
    fn anchor(&self) -> Result<()> {
        let key = Self::profile_key();
        let doc = store::read::<Option<Uuid>>(&key).map_err(storage)?;
        match doc.value {
            Some(id) if id == self.tenant => Ok(()),
            None if doc.stamp.is_none() && self.tenant == self.route => {
                store::write(&key, None, &Some(self.tenant), || self.active()).map_err(storage)?;
                Ok(())
            }
            _ => Err(Stale),
        }
    }
    pub(crate) fn verify_scope(&self, scope: Option<Uuid>) -> Result<()> {
        if scope.is_none() || self.scope != scope {
            return Err(Stale);
        }
        Ok(())
    }
    fn key(&self, key: &str) -> String {
        format!("{}/{key}", self.id)
    }
    fn active(&self) -> bool {
        self.db
            .route_incarnation()
            .is_ok_and(|id| id == self.route.to_string())
    }
}

struct Editor {
    scope: Option<Uuid>,
    stamp: Option<Uuid>,
    state: SelectionRewrite,
}
#[derive(Default)]
pub(crate) struct Host {
    pub(crate) project_gate: std::sync::RwLock<()>,
    editor: Mutex<Option<Editor>>,
    pub(crate) review_gate: Mutex<()>,
    pub(crate) first_use_gate: Mutex<()>,
    session_start: first_use::SessionStart,
    handoff: Mutex<Option<handoff::host::Ticket>>,
    team_preview: Mutex<Option<team::Ticket>>,
    method_tickets: Mutex<methods::host::Tickets>,
    pub(crate) catalog_tickets: Mutex<catalog::Tickets>,
    pub(crate) persona_control: persona::Control,
    pub(crate) persona_preview: Mutex<Option<persona::Plan>>,
    pub(crate) rules_preview: Mutex<Option<memory::rules::Plan>>,
}

impl Host {
    fn edit<T>(
        &self,
        ctx: &Workspace,
        guard: Option<&Focus>,
        persist: bool,
        change: impl FnOnce(&mut SelectionRewrite) -> Result<T>,
    ) -> Result<T> {
        let key = ctx.key("selection");
        let mut cell = self.editor.lock().map_err(|_| Storage)?;
        let loaded = store::read::<Option<Checkpoint>>(&key).map_err(storage)?;
        let mut editor = match cell.take() {
            Some(c) if c.scope == ctx.scope && c.stamp == loaded.stamp => c,
            _ => Editor {
                scope: ctx.scope,
                stamp: loaded.stamp,
                state: loaded
                    .value
                    .map(SelectionRewrite::restore)
                    .transpose()?
                    .unwrap_or_default(),
            },
        };
        if let Some(req) = editor.state.recoverable() {
            let id = Uuid::parse_str(&req.draft_id).map_err(|_| Storage)?;
            if let Some(reply) = ctx.lookup(id, Some(req.draft_version))? {
                editor.state.recover_preview(reply.output_text)?;
            }
        }
        let pending = editor.state.snapshot().pending_id;
        let result = change(&mut editor.state);
        if persist {
            // finish can clear a pending send on an explicit rejection even
            // when it returns an error. Keep the cache empty on failed commit.
            let valid = || guard.is_none_or(current) && ctx.active();
            if !valid() {
                return Err(NotFocused);
            }
            ctx.anchor()?;
            let checkpoint = Some(editor.state.checkpoint());
            // Only a successful explicit save of unchanged pending text can
            // clear an unresolved selection. Never label it a completed edit.
            let reviewed = pending.filter(|_| {
                guard.is_some() && result.is_ok() && editor.state.snapshot().pending_id.is_none()
            });
            let stamp = if let Some(raw) = reviewed {
                let id = Uuid::parse_str(&raw).map_err(|_| Storage)?;
                store::write_pair(
                    (&key, editor.stamp, &checkpoint),
                    (&ctx.reviewed_key(id), None, &Some(id)),
                    valid,
                )
            } else {
                store::write(&key, editor.stamp, &checkpoint, valid)
            };
            editor.stamp = Some(stamp.map_err(storage)?);
        }
        *cell = Some(editor);
        result
    }
    pub(crate) fn read(&self, ctx: &Workspace) -> Result<Snapshot> {
        self.edit(ctx, None, false, |s| Ok(s.snapshot()))
    }
    pub(crate) fn save(&self, ctx: &Workspace, f: Focus, req: SaveRequest) -> Result<Snapshot> {
        self.edit(ctx, Some(&f), true, |s| s.save(f.clone(), req))
    }
    pub(crate) fn prepare_selection(
        &self,
        ctx: &Workspace,
        f: Focus,
        req: SelectionRequest,
    ) -> Result<Review> {
        let src = ctx.source()?.ok_or(Unavailable)?.selection();
        self.edit(ctx, Some(&f), true, |s| s.prepare(f.clone(), req, src))
    }
    pub(crate) fn generate(
        &self,
        ctx: &Workspace,
        f: Focus,
        req: ConfirmRequest,
    ) -> Result<Snapshot> {
        let source = ctx.source()?.ok_or(Unavailable)?.selection();
        let id = Uuid::parse_str(&req.draft_id).map_err(|_| Stale)?;
        let version = NonZeroU64::new(req.draft_version).ok_or(Stale)?;
        let ticket = self.edit(ctx, Some(&f), true, |s| s.begin(f.clone(), req, &source))?;
        let answer = ctx
            .send(
                f,
                id,
                version,
                ticket.selection().to_owned(),
                source.revision,
                None,
            )
            .map(|r| r.output_text);
        // No replace capability is restored after focus loss or restart.
        self.edit(ctx, None, true, |s| s.finish(ticket, answer))
    }
    pub(crate) fn replace(
        &self,
        ctx: &Workspace,
        f: Focus,
        req: ReplaceRequest,
    ) -> Result<Snapshot> {
        self.edit(ctx, Some(&f), true, |s| s.replace(f.clone(), req))
    }
    pub(crate) fn undo(&self, ctx: &Workspace, f: Focus, req: UndoRequest) -> Result<Snapshot> {
        self.edit(ctx, Some(&f), true, |s| s.undo(f.clone(), req))
    }
}
