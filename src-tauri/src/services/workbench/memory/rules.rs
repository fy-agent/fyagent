//! Only the native picker supplies a parent. A renderer can confirm the exact
//! short-lived preview once. Never store unowned sections in the memory ledger.
use super::*;
use crate::config::{ExportFailure, RulePermissions, RuleStage};
use sha2::{Digest, Sha256};

fn user<T>(op: impl FnOnce() -> Result<T>) -> Result<T> {
    crate::services::change_snapshot::as_user(|| Ok(op())).map_err(storage)?
}
fn hash(text: &str) -> [u8; 32] {
    Sha256::digest(text.as_bytes()).into()
}

use crate::{
    config::{ExportDestination, Identity},
    services::managed_block::{self as block, Consent, Request, Status, Target},
};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Select {
    expected_revision: Uuid,
    item_id: Uuid,
    version: u64,
    filename: String,
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Decision {
    Bind,
    Sync,
    Import,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Confirm {
    token: Uuid,
    decision: Decision,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    item: Uuid,
    text: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Link {
    id: Uuid,
    project: Uuid,
    path: PathBuf,
    parent: Identity,
    base: Option<Body>,
    // Retain only the owner and digest of a superseded or withdrawn body.
    // This also lets a post-restore check recognize a returned projection.
    #[serde(default)]
    retired: BTreeSet<(Uuid, [u8; 32])>,
    // Durable before publication. A restart can distinguish the old and
    // new projection by reading the managed body, without replaying a write.
    pending: Option<Body>,
}
fn agent(t: Target) -> &'static str {
    match t {
        Target::Agents => "codex",
        Target::Claude => "claude-code",
    }
}
fn read(path: &Path) -> Result<(ExportDestination, Identity, Option<Vec<u8>>)> {
    user(|| ExportDestination::capture_rules(path).map_err(|_| Storage))
}
fn target(path: &Path) -> Result<Target> {
    path.file_name()
        .and_then(|v| v.to_str())
        .and_then(Target::from_filename)
        .ok_or(UnsafeInput)
}
fn managed_text(p: &block::Preview) -> Result<Option<String>> {
    p.managed()
        .map(|bytes| {
            let text = std::str::from_utf8(bytes).map_err(|_| UnsafeInput)?;
            text_value(&text.replace("\r\n", "\n"))?;
            if text.encode_utf16().count() > 16000 {
                return Err(TooLong);
            }
            Ok(text.to_owned())
        })
        .transpose()
}
fn observed(t: Target, bytes: Option<&[u8]>) -> Result<Option<String>> {
    let probe = block::preview(
        t,
        bytes,
        Request::Bind {
            proposed: b"observe",
        },
    )
    .map_err(|_| UnsafeInput)?;
    managed_text(&probe)
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Publication {
    item: Uuid,
    body_hash: [u8; 32],
    file_hash: [u8; 32],
    identity: Identity,
}
impl Link {
    fn publication_key(&self, w: &Workspace) -> String {
        w.key(&format!("rule-publication/{}", self.id))
    }
    fn later_owner(&self, later: &[Link], text: &str) -> bool {
        later.iter().any(|other| {
            other.parent == self.parent
                && other.path.file_name() == self.path.file_name()
                && other
                    .base
                    .iter()
                    .chain(&other.pending)
                    .any(|b| b.text == text)
        })
    }
    // A file can be restored independently of the business database. Only
    // a verified absence, or a live separately approved body, can reuse a receipt.
    pub(super) fn still_absent(
        &self,
        project: Uuid,
        id: &str,
        item: &str,
        later: &[Link],
    ) -> Option<bool> {
        if self.project != project || self.id.to_string() != id {
            return None;
        }
        let Ok((_, parent, bytes)) = read(&self.path) else {
            return Some(false);
        };
        if parent != self.parent {
            return Some(false);
        }
        let result = target(&self.path).and_then(|t| observed(t, bytes.as_deref()));
        Some(match result {
            Ok(None) => true,
            Ok(Some(text)) => {
                self.later_owner(later, &text)
                    || self.base.iter().chain(&self.pending).any(|b| {
                        b.text == text
                            && (b.item.to_string() != item
                                || !self.retired.contains(&(b.item, hash(&text))))
                    })
            }
            Err(_) => false,
        })
    }
    pub(super) fn receipt(&self, project: Uuid, receipt: &policy::Receipt) -> Option<Value> {
        let policy::Target::ManagedBlock { id, .. } = &receipt.target else {
            return None;
        };
        if self.project != project || *id != self.id.to_string() {
            return None;
        }
        let name = target(&self.path).ok()?.filename();
        let folder = self
            .path
            .parent()?
            .file_name()?
            .to_str()
            .filter(|s| !s.chars().any(char::is_control) && !privacy::sensitive(s))
            .unwrap_or("项目文件夹");
        let status = match receipt.observation {
            Some(policy::Observation::Absent) => "cleared",
            Some(policy::Observation::Offline) => "offline",
            Some(policy::Observation::Failed | policy::Observation::Present) => "changed",
            None => "unverified",
        };
        Some(json!({"filename":name,"folder":folder,"targetId":self.id,"status":status}))
    }
    fn stage_key(&self, w: &Workspace) -> String {
        w.key(&format!("rules-stage/{}", self.id))
    }
    fn clear_stage(&self, w: &Workspace, dest: &ExportDestination) -> Result<Option<Uuid>> {
        let key = self.stage_key(w);
        let prior = store::read::<Option<RuleStage>>(&key).map_err(storage)?;
        if let Some(stage) = prior.value {
            user(|| {
                dest.clear_rule_stage(&stage)
                    .map_err(|_| PendingVerification)
            })?;
            return store::write(&key, prior.stamp, &Option::<RuleStage>::None, || w.active())
                .map(Some)
                .map_err(storage);
        }
        Ok(prior.stamp)
    }
    fn publish(&self, w: &Workspace, dest: ExportDestination, data: &[u8]) -> Result<()> {
        let key = self.stage_key(w);
        let stamp = self.clear_stage(w, &dest)?;
        let proof_key = self.publication_key(w);
        let prior = store::read::<Option<Publication>>(&proof_key).map_err(storage)?;
        let result = user(|| {
            Ok(dest.publish_rules(data, |stage| {
                // The journal and identity must be durable before the rename.
                // Retain only a digest and physical file id across a crash.
                if let Some(candidate) = &self.pending {
                    let proof = Publication {
                        item: candidate.item,
                        body_hash: hash(&candidate.text),
                        file_hash: Sha256::digest(data).into(),
                        identity: stage.temporary_identity(),
                    };
                    store::write_pair(
                        (&key, stamp, &Some(stage)),
                        (&proof_key, prior.stamp, &Some(proof)),
                        || w.active(),
                    )
                    .map(|_| ())
                } else {
                    store::write(&key, stamp, &Some(stage), || w.active()).map(|_| ())
                }
            }))
        })?;
        let (check, parent, _) = read(&self.path).map_err(|_| PendingVerification)?;
        if parent != self.parent {
            return Err(PendingVerification);
        }
        self.clear_stage(w, &check)
            .map_err(|_| PendingVerification)?;
        result.map(|_| ()).map_err(|err| match err {
            ExportFailure::BeforeReplace | ExportFailure::ConfirmationRequired => Stale,
            ExportFailure::Unknown => PendingVerification,
        })
    }
    fn retire(&mut self) {
        if let Some(old) = self.base.take() {
            self.retired.insert((old.item, hash(&old.text)));
        }
    }

    fn resolve_pending(&mut self, live: Option<&str>) -> Result<()> {
        if let Some(candidate) = self.pending.take() {
            if Some(candidate.text.as_str()) == live {
                self.retire();
                self.base = Some(candidate);
            } else if self.base.as_ref().map(|b| b.text.as_str()) != live {
                self.pending = Some(candidate);
                return Err(PendingVerification);
            }
        }
        Ok(())
    }
    pub(super) fn projection(&self, project: Uuid, item: Uuid) -> Result<Option<policy::Target>> {
        if self.project != project
            || !(self
                .base
                .iter()
                .chain(&self.pending)
                .any(|b| b.item == item)
                || self.retired.iter().any(|(owner, _)| *owner == item))
        {
            return Ok(None);
        }
        Ok(Some(policy::Target::ManagedBlock {
            agent: agent(target(&self.path)?).into(),
            id: self.id.to_string(),
        }))
    }
    fn cleanup(&mut self, w: &Workspace, item: Uuid, owner: &str, later: &[Link]) -> Result<()> {
        let t = target(&self.path)?;
        if agent(t) != owner {
            return Err(Stale);
        }
        let (dest, parent, live) = read(&self.path)?;
        if parent != self.parent {
            return Err(Stale);
        }
        self.clear_stage(w, &dest)?;
        let body = observed(t, live.as_deref())?;
        self.resolve_pending(body.as_deref())?;
        let owns = self.base.as_ref().is_some_and(|b| b.item == item);
        if let Some(text) = body.as_deref() {
            // A later, independently approved binding takes precedence over
            // a stale cleanup retry, even if the requested text was identical.
            if !owns
                && (self.later_owner(later, text)
                    || self
                        .base
                        .as_ref()
                        .is_some_and(|b| b.item != item && b.text == text))
            {
                return Ok(());
            }
            let known = self
                .base
                .as_ref()
                .is_some_and(|b| b.item == item && b.text == text)
                || self.retired.contains(&(item, hash(text)));
            if !known {
                let proof = store::read::<Option<Publication>>(&self.publication_key(w))
                    .map_err(storage)?
                    .value
                    .ok_or(Stale)?;
                if proof.item != item
                    || Some(proof.identity) != dest.file_identity()
                    || proof.body_hash != hash(text)
                    || proof.file_hash
                        != <[u8; 32]>::from(Sha256::digest(live.as_deref().ok_or(Stale)?))
                {
                    return Err(Stale);
                }
            }
            let plan = block::preview(
                t,
                live.as_deref(),
                Request::Withdraw {
                    base: Some(text.as_bytes()),
                },
            )
            .map_err(|_| Stale)?;
            let applied = plan
                .apply(t, live.as_deref(), Consent::Withdraw)
                .map_err(|_| Stale)?;
            let next = applied.next.ok_or(Storage)?;
            self.publish(w, dest, &next)?;
            let (_, after, bytes) = read(&self.path)?;
            if after != parent
                || bytes.as_deref() != Some(next.as_slice())
                || observed(t, bytes.as_deref())?.is_some()
            {
                return Err(PendingVerification);
            }
        }
        if owns {
            self.retire();
        }
        Ok(())
    }
}
pub(super) fn clean(
    w: &Workspace,
    links: &mut [Link],
    project: Uuid,
    id: &str,
    item: &str,
    owner: &str,
) -> policy::Observation {
    let Some(index) = links
        .iter()
        .position(|l| l.project == project && l.id.to_string() == id)
    else {
        return policy::Observation::Failed;
    };
    let (earlier, later) = links.split_at_mut(index + 1);
    let link = &mut earlier[index];
    let Ok(item) = Uuid::parse_str(item) else {
        return policy::Observation::Failed;
    };
    match link.cleanup(w, item, owner, later) {
        Ok(()) => policy::Observation::Absent,
        Err(Storage) => policy::Observation::Offline,
        _ => policy::Observation::Failed,
    }
}

pub(crate) struct Plan {
    token: Uuid,
    issued: Instant,
    project: Uuid,
    scope: Option<Uuid>,
    select: Select,
    link: Link,
    plan: block::Preview,
    original: Option<Vec<u8>>,
    file_identity: Option<Identity>,
    permissions: Option<RulePermissions>,
}
impl Workspace {
    pub(crate) fn preview_rules(&self, dir: &Path, req: Select) -> Result<(Plan, Value)> {
        let t = Target::from_filename(&req.filename).ok_or(UnsafeInput)?;
        let path = dir.join(t.filename());
        if !dir.is_absolute() || path.to_str().is_none() {
            return Err(UnsafeInput);
        }
        let folder = dir
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty() && !s.chars().any(char::is_control) && !privacy::sensitive(s))
            .ok_or(UnsafeInput)?;
        let loaded = self.load_memory()?;
        if loaded.revision != Some(req.expected_revision) {
            return Err(Stale);
        }
        let library = &loaded.library;
        let entry = &library.items[library.locate(self.id, req.item_id, req.version)?];
        let (scope, agents) = access(entry, self.id).ok_or(Stale)?;
        if scope != "project"
            || entry.paused
            || !matches!(entry.expiry, Expiry::Manual)
            || !agents.contains(agent(t))
        {
            return Err(UnsafeInput);
        }
        text_value(&entry.text)?;
        let (dest, parent, original) = read(&path)?;
        let mut link = match library.links.iter().find(|l| {
            (l.base.is_some() || l.pending.is_some())
                && l.parent == parent
                && l.path.file_name() == path.file_name()
        }) {
            Some(l) if l.project != self.id => return Err(Stale),
            Some(l) => l.clone(),
            None => Link {
                id: Uuid::new_v4(),
                project: self.id,
                path: path.clone(),
                parent,
                base: None,
                pending: None,
                retired: BTreeSet::new(),
            },
        };
        if library.jobs.iter().any(|c| {
            !c.job.complete() && c.job.receipts().iter().any(|r|
            matches!(&r.target,policy::Target::ManagedBlock{id,..} if *id==link.id.to_string())
        )
        }) {
            return Err(PendingVerification);
        }
        link.path = path;
        if link.pending.is_some() {
            link.resolve_pending(observed(t, original.as_deref())?.as_deref())?;
        }
        let proposed = entry.text.as_bytes();
        let request = match link.base.as_ref() {
            Some(base) => Request::Sync {
                base: Some(base.text.as_bytes()),
                proposed,
            },
            None => Request::Bind { proposed },
        };
        let plan = block::preview(t, original.as_deref(), request).map_err(|_| UnsafeInput)?;
        let current = managed_text(&plan)?;
        let status = match plan.status() {
            Status::Bind => "bind",
            Status::Adopt => "adopt",
            Status::Update => "update",
            Status::Unchanged => "unchanged",
            Status::Import => "import",
            Status::Conflict => "conflict",
            Status::Withdraw => return Err(Storage),
        };
        let token = Uuid::new_v4();
        let view = json!({"scope":self.scope,"token":token,"itemId":req.item_id,"filename":t.filename(),"folder":folder,"status":status,"current":current,"proposed":entry.text});
        Ok((
            Plan {
                token,
                issued: Instant::now(),
                project: self.id,
                scope: self.scope,
                select: req,
                link,
                plan,
                original,
                file_identity: dest.file_identity(),
                permissions: dest.rule_permissions(),
            },
            view,
        ))
    }
    pub(crate) fn confirm_rules(&self, p: Plan, confirm: Confirm) -> Result<Value> {
        let Plan {
            token,
            issued,
            project,
            scope,
            select,
            mut link,
            plan,
            original,
            file_identity,
            permissions,
        } = p;
        if token != confirm.token || self.id != project || self.scope != scope {
            return Err(Stale);
        }
        if issued.elapsed() > Duration::from_secs(180) {
            return Err(Expired);
        }
        let mut loaded = self.load_memory()?;
        if loaded.revision != Some(select.expected_revision) {
            return Err(Stale);
        }
        let t = target(&link.path)?;
        let (dest, parent, live) = read(&link.path)?;
        if live != original
            || parent != link.parent
            || dest.file_identity() != file_identity
            || dest.rule_permissions() != permissions
        {
            return Err(Stale);
        }
        link.clear_stage(self, &dest)?;
        let consent = match (plan.status(), confirm.decision) {
            (Status::Bind | Status::Adopt, Decision::Bind) => Consent::Bind,
            (Status::Unchanged | Status::Update, Decision::Sync) => Consent::Sync,
            (Status::Import, Decision::Import) => {
                let text = managed_text(&plan)?.ok_or(Stale)?;
                let capture = Capture {
                    id: Uuid::new_v4().to_string(),
                    revision: 1,
                    text: text_value(&text.replace("\r\n", "\n"))?,
                    source: policy::Provenance {
                        origin: Origin::Repository,
                        locator: format!("{} · 受管区段", t.filename()),
                        captured_at: timestamp(),
                    },
                    confidence: Confidence::Unknown,
                };
                capture
                    .validate(timestamp(), &loaded.library.floors)
                    .map_err(|_| UnsafeInput)?;
                loaded.library.drafts.push(Draft {
                    project: self.id,
                    capture,
                });
                self.write_memory(&mut loaded)?;
                return Ok(json!({"scope":self.scope,"token":token,"status":"captured"}));
            }
            _ => return Err(UnsafeInput),
        };
        let applied = plan.apply(t, live.as_deref(), consent).map_err(|_| Stale)?;
        if applied.next.is_some() && !dest.allows_rule_write() {
            return Err(Stale);
        }
        let body = Body {
            item: select.item_id,
            text: String::from_utf8(applied.base.ok_or(Storage)?).map_err(|_| Storage)?,
        };
        if applied.next.as_ref().is_some_and(|b| b.len() > 1024 * 1024) {
            return Err(TooLong);
        }
        if observed(t, applied.next.as_deref().or(live.as_deref()))?.as_deref()
            != Some(body.text.as_str())
        {
            return Err(UnsafeInput);
        }
        let index = loaded
            .library
            .links
            .iter()
            .position(|l| l.id == link.id)
            .unwrap_or(loaded.library.links.len());
        link.pending = Some(body);
        let links = &mut loaded.library.links;
        if index == links.len() {
            links.push(link);
        } else {
            links[index] = link;
        }
        let mut committed = self.write_memory(&mut loaded)?;
        let row = &mut committed.library.links[index];
        let expected = match applied.next {
            Some(next) => {
                if next.len() > 1024 * 1024 || !self.active() {
                    return Err(Stale);
                }
                if let Err(error) = row.publish(self, dest, &next) {
                    if matches!(error, Stale) {
                        row.pending = None;
                        self.write_memory(&mut committed)
                            .map_err(|_| PendingVerification)?;
                    }
                    return Err(error);
                }
                Some(next)
            }
            None => live,
        };
        let (_, after, actual) = read(&row.path).map_err(|_| PendingVerification)?;
        if actual != expected
            || after != parent
            || observed(t, actual.as_deref())
                .map_err(|_| PendingVerification)?
                .as_deref()
                != row.pending.as_ref().map(|b| b.text.as_str())
        {
            return Err(PendingVerification);
        }
        row.retire();
        row.base = row.pending.take();
        self.write_memory(&mut committed)
            .map_err(|_| PendingVerification)?;
        Ok(json!({"scope":self.scope,"token":token,"status":"verified"}))
    }
}

#[cfg(test)]
mod tests;
