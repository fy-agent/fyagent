//! Personal OMP MCP changes, serialized with model-profile changes. The
//! native host supplies a freshly verified installation and live readback.
//! The writable path is always resolved locally by the model config owner.
use super::{lock_omp_file, resolve_omp_paths};
use crate::{
    config::ExportDestination,
    scoped_assignment::{
        self as ledger,
        omp_tool::{
            content_rev, judge_readback, plan_add_server, plan_remove_server, Observed,
            OmpMcpOriginal, Stage, Target,
        },
        Authority, Entry, Intent, Kind, Observation, Preview, Product, Receipt, Status,
        WriteOutcome,
    },
    AppError, Database,
};
use std::path::Path;

pub struct CurrentOmp<'a> {
    pub installation: &'a str,
    pub account: &'a str,
    pub version: &'a str,
    pub authority: Authority,
    pub target: Target<'a>,
    pub observed: Observed<'a>,
}

/// Unserializable. The before/after documents may include private user data.
pub struct PersonalUndo {
    before: Option<String>,
    written: String,
    binding: String,
}

pub struct PersonalPlan {
    preview: Preview,
    after: Option<String>,
    undo: Option<PersonalUndo>,
}

impl PersonalPlan {
    pub fn status(&self) -> Status {
        self.preview.status
    }
}

fn changed() -> AppError {
    AppError::Conflict("OMP 的环境或工具设置已变化，请重新读取。".into())
}

struct Captured {
    destination: ExportDestination,
    root: String,
    file: Option<String>,
    text: Option<String>,
    revision: String,
    source: String,
}

impl CurrentOmp<'_> {
    fn capture(&self) -> Result<Captured, AppError> {
        let paths = resolve_omp_paths()?;
        if self.version != "19.8.0"
            || !self.authority.read
            || self.target.profile != paths.profile
            || self.observed.current_profile != paths.profile
            || paths.agent_dir != Path::new(self.target.agent_dir)
            || paths.agent_dir == Path::new(self.target.other_agent_dir)
            || paths.agent_dir.components().any(|part| {
                let s = part.as_os_str().to_string_lossy().to_ascii_lowercase();
                matches!(s.as_str(), ".pi" | ".agents" | ".agent" | ".." | ".")
            })
        {
            return Err(changed());
        }
        let path = paths.agent_dir.join("mcp.json");
        let (destination, directory, bytes) = ExportDestination::capture_rules(&path)?;
        let root = serde_json::to_string(&directory).map_err(|_| changed())?;
        let file = destination
            .file_identity()
            .map(|id| serde_json::to_string(&id))
            .transpose()
            .map_err(|_| changed())?;
        let text = bytes
            .map(String::from_utf8)
            .transpose()
            .map_err(|_| changed())?;
        let revision = format!(
            "{}:{}",
            file.as_deref().unwrap_or("absent"),
            content_rev(text.as_deref())
        );
        let source = content_rev(Some(self.target.spec_json));
        Ok(Captured {
            destination,
            root,
            file,
            text,
            revision,
            source,
        })
    }

    fn binding(&self, snap: &Captured) -> Result<String, AppError> {
        let context = serde_json::to_string(&[
            self.installation,
            self.account,
            self.version,
            self.target.profile,
            &snap.root,
            self.target.server_id,
            &snap.source,
            &snap.revision,
        ])
        .map_err(|_| changed())?;
        Ok(content_rev(Some(&context)))
    }

    fn observation<'a>(
        &'a self,
        snap: &'a Captured,
        stage: Stage,
    ) -> Result<Observation<'a>, AppError> {
        let entry = match stage {
            Stage::Absent => Entry::Absent,
            _ => Entry::Personal {
                digest: &snap.source,
                identity: snap.file.as_deref().ok_or_else(changed)?,
                effective: stage == Stage::Queried,
            },
        };
        Ok(Observation {
            product: Product::Omp,
            kind: Kind::Mcp,
            version: self.version,
            installation: self.installation,
            account: self.account,
            environment: self.target.profile,
            root_identity: &snap.root,
            resource_id: self.target.server_id,
            source_digest: &snap.source,
            revision: &snap.revision,
            entry,
            authority: self.authority,
        })
    }

    fn stage(&self, snap: &Captured) -> Result<Stage, AppError> {
        if snap.text.as_deref() != self.observed.alpha_mcp {
            return Err(changed());
        }
        judge_readback(&self.target, &self.observed).map_err(|_| changed())
    }
}

/// An undo handle can only be obtained by applying a successful add.
pub fn preview_current(
    db: &Database,
    live: &CurrentOmp<'_>,
    undo: Option<&PersonalUndo>,
) -> Result<PersonalPlan, AppError> {
    let _guard = lock_omp_file()?;
    let snap = live.capture()?;
    let stage = live.stage(&snap)?;
    let native = live.observation(&snap, stage)?;
    let intent = if undo.is_some() {
        Intent::Withdraw
    } else {
        Intent::Assign
    };
    let preview = ledger::preview(db, &native, intent)?;
    if preview.status != Status::Ready {
        return Ok(PersonalPlan {
            preview,
            after: None,
            undo: None,
        });
    }
    if !snap.destination.allows_rule_write() {
        return Err(changed());
    }
    let (after, undo) = match undo {
        None => {
            let text = plan_add_server(live.version, &live.target, &live.observed)
                .map_err(|_| changed())?;
            (
                Some(text.clone()),
                Some(PersonalUndo {
                    before: snap.text,
                    written: text,
                    binding: String::new(),
                }),
            )
        }
        Some(undo) => {
            if undo.binding != live.binding(&snap)? {
                return Err(changed());
            }
            let original = undo
                .before
                .as_deref()
                .map_or(OmpMcpOriginal::Absent, OmpMcpOriginal::Present);
            let before = plan_remove_server(
                live.version,
                &live.target,
                &live.observed,
                original,
                &undo.written,
            )
            .map_err(|_| changed())?;
            (before.map(str::to_owned), None)
        }
    };
    Ok(PersonalPlan {
        preview,
        after,
        undo,
    })
}

pub fn apply_current(
    db: &Database,
    mut plan: PersonalPlan,
    fresh: &CurrentOmp<'_>,
) -> Result<(Receipt, Option<PersonalUndo>), AppError> {
    let _guard = lock_omp_file()?;
    let snap = fresh.capture()?;
    let native = fresh.observation(&snap, fresh.stage(&snap)?)?;
    let mut published = false;
    let receipt = ledger::apply(db, &plan.preview, &native, || {
        // Re-read after the database claim, including the identity of
        // unchanged sibling entries even when our server was absent.
        let next = fresh.capture()?;
        if next.root != snap.root || next.file != snap.file || next.text != snap.text {
            return Ok(WriteOutcome::not_written());
        }
        match &plan.after {
            Some(bytes) => {
                next.destination
                    .publish_rules(bytes.as_bytes(), |_| Ok(()))
                    .map_err(|_| changed())?;
            }
            None => next.destination.remove_captured()?,
        }
        let saved = fresh.capture()?;
        if saved.root != snap.root || saved.text != plan.after {
            return Err(changed());
        }
        let stage = if plan.undo.is_some() {
            Stage::ConfigSaved
        } else {
            Stage::Absent
        };
        if let Some(undo) = plan.undo.as_mut() {
            undo.binding = fresh.binding(&saved)?;
        }
        published = true;
        Ok(WriteOutcome::observed(&fresh.observation(&saved, stage)?))
    })?;
    Ok((receipt, if published { plan.undo } else { None }))
}

/// A saved file alone never marks a server as successfully used.
pub fn verify_current(db: &Database, live: &CurrentOmp<'_>) -> Result<Receipt, AppError> {
    let _guard = lock_omp_file()?;
    let snap = live.capture()?;
    ledger::reconcile(db, &live.observation(&snap, live.stage(&snap)?)?)
}

#[cfg(test)]
mod tests;
