//! The encrypted profile owns accepted text, review drafts, revocation floors
//! and cleanup receipts. A business database restore cannot replace them.
mod corrections;
pub mod notice;
mod proposals;
pub(crate) mod rules;
use super::experience::Proposal;
use super::*;
use crate::services::{external_agents::AgentCatalogId, memory_policy as policy};
use policy::{Capture, Confidence, Expiry, ForgetJob, MemoryItem, Origin, Scope, UserScope};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    project: Uuid,
    capture: Capture,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cleanup {
    project: Uuid,
    job: ForgetJob,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Library {
    nonce: Uuid,
    route: Uuid,
    drafts: Vec<Draft>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    proposals: Vec<proposals::Accepted>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    corrections: Vec<corrections::Correction>,
    pub(super) items: Vec<MemoryItem>,
    pub(super) floors: policy::Floors,
    jobs: Vec<Cleanup>,
    #[serde(default)]
    links: Vec<rules::Link>,
}
pub(super) struct Loaded {
    pub(super) library: Library,
    pub(super) revision: Option<Uuid>,
    guard: Option<Uuid>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct EditMemory {
    expected_revision: Option<Uuid>,
    change: Change,
}
#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Change {
    Capture {
        text: String,
    },
    AdoptProposal {
        id: Uuid,
        version: u64,
        proposal: Proposal,
        proposal_source: String,
    },
    Confirm {
        id: Uuid,
        version: u64,
        text: String,
        scope: Audience,
        allowed_agents: Vec<AgentCatalogId>,
        expires_at_ms: Option<i64>,
        rule_key: Option<String>,
    },
    Dismiss {
        id: Uuid,
        version: u64,
    },
    Withdraw {
        id: Uuid,
        version: u64,
    },
    Narrow {
        id: Uuid,
        version: u64,
        allowed_agents: Vec<AgentCatalogId>,
    },
    Pause {
        id: Uuid,
        version: u64,
        paused: bool,
    },
    RetryCleanup,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Audience {
    Project,
    Personal,
}

fn timestamp() -> i64 {
    chrono::Utc::now().timestamp()
}
fn text_value(text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.contains('\0') || privacy::sensitive(text) {
        return Err(UnsafeInput);
    }
    if text.chars().count() > 4000 {
        return Err(TooLong);
    }
    Ok(text.to_owned())
}
fn catalog(agents: &[AgentCatalogId]) -> Result<BTreeSet<String>> {
    if agents.is_empty() {
        return Err(UnsafeInput);
    }
    let ids: BTreeSet<String> = agents
        .iter()
        .map(|v| {
            serde_json::to_value(v)
                .ok()
                .and_then(|id| id.as_str().map(str::to_owned))
                .ok_or(Storage)
        })
        .collect::<Result<_>>()?;
    if ids.len() != agents.len() {
        return Err(UnsafeInput);
    }
    Ok(ids)
}
fn access(item: &MemoryItem, id: Uuid) -> Option<(&'static str, &BTreeSet<String>)> {
    match &item.scope {
        Scope::User(UserScope::Personal { allowed_agents }) => Some(("personal", allowed_agents)),
        Scope::User(UserScope::Project {
            project_id,
            allowed_agents,
        }) if *project_id == id.to_string() => Some(("project", allowed_agents)),
        _ => None,
    }
}
impl Library {
    fn locate(&self, project: Uuid, id: Uuid, version: u64) -> Result<usize> {
        self.items
            .iter()
            .position(|m| {
                m.id == id.to_string()
                    && version == m.revision
                    && access(m, project).is_some()
                    && self.floors.permits(m)
            })
            .ok_or(Stale)
    }
    fn draft(&mut self, project: Uuid, id: Uuid, version: u64) -> Result<Capture> {
        let index = self
            .drafts
            .iter()
            .position(|d| {
                d.project == project
                    && d.capture.id == id.to_string()
                    && d.capture.revision == version
            })
            .ok_or(Stale)?;
        Ok(self.drafts.remove(index).capture)
    }
    fn revoke(
        &mut self,
        project: Uuid,
        id: Uuid,
        version: u64,
        action: policy::Action,
    ) -> Result<()> {
        let index = self.locate(project, id, version)?;
        let item = &self.items[index];
        let agents = access(item, project).ok_or(Stale)?.1;
        let mut targets: BTreeSet<_> = agents
            .iter()
            .map(|agent| policy::Target::Projection {
                agent: agent.clone(),
                id: item.id.clone(),
            })
            .collect();
        for link in &self.links {
            if let Some(target) = link.projection(project, id)? {
                targets.insert(target);
            }
        }
        let mut change =
            policy::revoke(item, version, &mut self.floors, action).map_err(|_| Stale)?;
        change.job.discover(&targets).map_err(|_| Storage)?;
        if let Some(retained) = change.retained {
            self.items[index] = retained;
        } else {
            self.items.remove(index);
        }
        self.jobs.push(Cleanup {
            project,
            job: change.job,
        });
        Ok(())
    }
    fn apply(&mut self, project: Uuid, change: Change) -> Result<()> {
        let t = timestamp();
        match change {
            Change::Capture { text } => {
                let capture = Capture {
                    id: Uuid::new_v4().to_string(),
                    text: text_value(&text)?,
                    revision: 1,
                    source: policy::Provenance {
                        origin: Origin::Manual,
                        locator: "本人在工作台记录".into(),
                        captured_at: t,
                    },
                    confidence: Confidence::Unknown,
                };
                capture.validate(t, &self.floors).map_err(|_| Storage)?;
                self.drafts.push(Draft { project, capture });
            }
            Change::AdoptProposal {
                id,
                version,
                proposal,
                proposal_source,
            } => {
                let draft = self.draft(project, id, version)?;
                self.adopt(project, draft, proposal, proposal_source)?;
            }
            Change::Confirm {
                id,
                version,
                text,
                scope,
                allowed_agents,
                expires_at_ms,
                rule_key,
            } => {
                let draft = self.draft(project, id, version)?;
                if draft.source.origin == Origin::Conversation {
                    // Limited suggestions cannot be promoted to generic memory.
                    return Err(UnsafeInput);
                }
                let allowed_agents = catalog(&allowed_agents)?;
                let scope = match scope {
                    Audience::Personal => UserScope::Personal { allowed_agents },
                    Audience::Project => UserScope::Project {
                        project_id: project.to_string(),
                        allowed_agents,
                    },
                };
                let expiry = match expires_at_ms {
                    None => Expiry::Manual,
                    Some(ms) if ms > 0 && ms <= 253402300799999 => Expiry::Until(ms / 1000),
                    _ => return Err(UnsafeInput),
                };
                let rule_key = rule_key.map(|k| k.trim().to_owned());
                if rule_key
                    .as_ref()
                    .is_some_and(|k| k.chars().count() > 80 || privacy::sensitive(k))
                {
                    return Err(UnsafeInput);
                }
                let review = policy::Review {
                    text: text_value(&text)?,
                    scope,
                    expiry,
                    rule_key,
                };
                let item = draft
                    .confirm(version, review, t, &self.floors)
                    .map_err(|_| UnsafeInput)?;
                self.items.push(item);
            }
            Change::Dismiss { id, version } => {
                self.draft(project, id, version)?;
            }
            Change::Withdraw { id, version } => {
                if !self.update_proposal(project, id, version, None)? {
                    self.revoke(project, id, version, policy::Action::Withdraw)?;
                }
            }
            Change::Narrow {
                id,
                version,
                allowed_agents,
            } => self.revoke(
                project,
                id,
                version,
                policy::Action::Narrow(catalog(&allowed_agents)?),
            )?,
            Change::Pause {
                id,
                version,
                paused,
            } => {
                if self.update_proposal(project, id, version, Some(paused))? {
                    return Ok(());
                }
                let index = self.locate(project, id, version)?;
                let item = &mut self.items[index];
                if item.paused == paused {
                    return Err(Stale);
                }
                item.paused = paused;
                item.revision = item.revision.checked_add(1).ok_or(Storage)?;
                if paused {
                    let mut targets = BTreeSet::new();
                    for link in &self.links {
                        if let Some(target) = link.projection(project, id)? {
                            targets.insert(target);
                        }
                    }
                    if !targets.is_empty() {
                        self.jobs.push(Cleanup {
                            project,
                            job: ForgetJob::pause_projections(item, &targets)
                                .map_err(|_| Storage)?,
                        });
                    }
                }
            }
            Change::RetryCleanup => {}
        }
        Ok(())
    }
}
impl Workspace {
    fn memory_key(&self, kind: &str) -> String {
        format!("{}/memory/{kind}", self.tenant)
    }

    // Keep a second authenticated reference in the same transaction. A
    // partial rollback, corrupt row or missing high-water mark is not empty.
    pub(super) fn load_memory(&self) -> Result<Loaded> {
        let state = store::read::<Library>(&self.memory_key("library")).map_err(storage)?;
        let control = store::read::<Option<Uuid>>(&self.memory_key("head")).map_err(storage)?;
        match (state.stamp, control.stamp, control.value) {
            (None, None, None) => {}
            (Some(_), Some(_), Some(id)) if !id.is_nil() && state.value.nonce == id => {}
            _ => return Err(Storage),
        }
        if !self.active() {
            return Err(Stale);
        }
        let mut library = state.value;
        if library.route != self.route {
            for cleanup in &mut library.jobs {
                cleanup.job.recheck_after_restore().map_err(|_| Storage)?;
            }
            library.route = self.route;
        }
        Ok(Loaded {
            library,
            revision: state.stamp,
            guard: control.stamp,
        })
    }

    fn write_memory(&self, doc: &mut Loaded) -> Result<Loaded> {
        self.anchor()?;
        doc.library.nonce = Uuid::new_v4();
        let revision = store::write_pair(
            (&self.memory_key("library"), doc.revision, &doc.library),
            (
                &self.memory_key("head"),
                doc.guard,
                &Some(doc.library.nonce),
            ),
            || self.active(),
        )
        .map_err(storage)?;
        let reread = self.load_memory()?;
        if reread.revision != Some(revision) || doc.library.nonce != reread.library.nonce {
            return Err(PendingVerification);
        }
        Ok(reread)
    }
    fn memory_view(&self, doc: &Loaded) -> Result<Value> {
        fn origin(value: Origin) -> Result<&'static str> {
            match value {
                Origin::Manual => Ok("manual"),
                Origin::Conversation => Ok("conversation"),
                Origin::Repository => Ok("repository"),
                _ => Err(Storage),
            }
        }
        let library = &doc.library;
        let t = timestamp();
        let mut captures = Vec::new();
        let source = std::cell::OnceCell::new();
        for d in &library.drafts {
            if d.project != self.id {
                continue;
            }
            let c = &d.capture;
            c.validate(t, &library.floors).map_err(|_| Storage)?;
            let mut entry = json!({"id":c.id,"version":c.revision,"text":c.text,"origin":origin(c.source.origin)?,"locator":c.source.locator,"capturedAtMs":c.source.captured_at*1000,"confidence":"unknown","reviewDue":c.review_due(t)});
            if crate::settings::codex_experience_enabled()
                && (matches!(c.source.origin, Origin::Conversation)
                    || Proposal::suggest(c).is_some())
            {
                if let Some(binding) = source.get_or_init(|| self.active_proposal_binding()) {
                    if let Some(rule) = library.suggestion(c, binding) {
                        if library.available(self.id, binding, rule) {
                            entry["proposal"] = json!(rule);
                            entry["proposalSource"] = json!(binding);
                        }
                    }
                }
            }
            if c.source.origin == Origin::Conversation && entry.get("proposal").is_none() {
                continue;
            }
            captures.push(entry);
        }
        let mut items = Vec::new();
        let ordinary = library.items.iter().map(|item| (item, None));
        let limited = library
            .proposals
            .iter()
            .map(|p| (&p.item, Some(p.proposal)));
        for (item, proposal) in ordinary.chain(limited) {
            let Some((scope, agents)) = access(item, self.id) else {
                continue;
            };
            if !library.floors.permits(item) {
                continue;
            }
            let expiry = match item.expiry {
                Expiry::Manual => None,
                Expiry::Until(v) => Some(v),
            };
            let mut entry = json!({"id":item.id,"version":item.revision,"text":item.text,"origin":origin(item.source.origin)?,"locator":item.source.locator,"capturedAtMs":item.source.captured_at*1000,"confidence":"user_confirmed","scope":scope,"allowedAgents":agents,"expiresAtMs":expiry.map(|v|v*1000),"ruleKey":item.rule_key,"paused":item.paused,"expired":expiry.is_some_and(|v|v<=t)});
            if let Some(rule) = proposal {
                entry["proposal"] = json!(rule);
            }
            items.push(entry);
        }
        let pending = library
            .jobs
            .iter()
            .filter(|j| j.project == self.id && !j.job.complete())
            .count();
        let mut view = json!({"scope":self.scope,"revision":doc.revision,"captures":captures,"items":items,"cleanupPending":pending});
        if pending > 0 {
            let mut details = Vec::new();
            for cleanup in library
                .jobs
                .iter()
                .filter(|j| j.project == self.id && !j.job.complete())
            {
                for receipt in cleanup.job.receipts() {
                    if let Some(detail) = library
                        .links
                        .iter()
                        .find_map(|l| l.receipt(self.id, receipt))
                    {
                        details.push(detail);
                    }
                }
            }
            if !details.is_empty() {
                view["cleanupTargets"] = Value::Array(details);
            }
        }
        Ok(view)
    }
    fn recheck_cleanup(&self, doc: &mut Loaded) -> Result<()> {
        let library = &mut doc.library;
        let mut checked = BTreeSet::new();
        for cleanup in library.jobs.iter_mut().rev() {
            if cleanup.project != self.id {
                continue;
            }
            let job = &mut cleanup.job;
            let mut restored = false;
            // Newer withdrawals include targets from earlier restrictions.
            // An offline target is pending once, at its latest generation.
            for receipt in job.receipts() {
                if let policy::Target::ManagedBlock { id, .. } = &receipt.target {
                    if checked.insert((job.item_id.clone(), id.clone()))
                        && job.complete()
                        && !library
                            .links
                            .iter()
                            .enumerate()
                            .find_map(|(i, l)| {
                                l.still_absent(self.id, id, &job.item_id, &library.links[i + 1..])
                            })
                            .unwrap_or(false)
                    {
                        restored = true;
                    }
                }
            }
            if restored {
                job.recheck_after_restore().map_err(|_| Storage)?;
            }
        }
        Ok(())
    }
    pub(crate) fn memory(&self) -> Result<Value> {
        let mut doc = self.load_memory()?;
        self.recheck_cleanup(&mut doc)?;
        self.memory_view(&doc)
    }
    // Called once at native startup under both gates. The read IPC never writes.
    pub(crate) fn resume_cleanup(&self) -> Result<()> {
        let projects: BTreeSet<_> = self
            .load_memory()?
            .library
            .jobs
            .iter()
            .map(|c| c.project)
            .collect();
        for id in projects {
            let mut owner = self.clone();
            owner.id = id;
            let mut doc = owner.load_memory()?;
            owner.recheck_cleanup(&mut doc)?;
            if doc
                .library
                .jobs
                .iter()
                .any(|c| c.project == id && !c.job.complete())
            {
                owner.edit_memory(EditMemory {
                    expected_revision: doc.revision,
                    change: Change::RetryCleanup,
                })?;
            }
        }
        Ok(())
    }
    pub(crate) fn edit_memory(&self, request: EditMemory) -> Result<Value> {
        let mut doc = self.load_memory()?;
        if request.expected_revision != doc.revision {
            return Err(Stale);
        }
        let start = if matches!(request.change, Change::RetryCleanup) {
            self.recheck_cleanup(&mut doc)?;
            0
        } else {
            doc.library.jobs.len()
        };
        if let Change::AdoptProposal {
            proposal_source, ..
        } = &request.change
        {
            if !crate::settings::codex_experience_enabled()
                || self.active_proposal_binding().as_ref() != Some(proposal_source)
            {
                return Err(Stale);
            }
        }
        doc.library.apply(self.id, request.change)?;
        let mut saved = self.write_memory(&mut doc)?;
        // Revocation is already durable. A crash between these two commits
        // leaves an outstanding job, never a reusable permission.
        let mut changed = false;
        let library = &mut saved.library;
        for cleanup in library.jobs.iter_mut().skip(start) {
            let job = &mut cleanup.job;
            if cleanup.project != self.id || job.complete() {
                continue;
            }
            let id = job.item_id.clone();
            let targets: BTreeSet<_> = job.receipts().iter().map(|r| r.target.clone()).collect();
            job.discover(&targets).map_err(|_| Storage)?;
            for target in targets {
                if let policy::Target::ManagedBlock {
                    agent,
                    id: target_id,
                } = &target
                {
                    if !self.active() {
                        return Err(PendingVerification);
                    }
                    let seen =
                        rules::clean(self, &mut library.links, self.id, target_id, &id, agent);
                    job.record(&id, job.generation, &target, seen)
                        .map_err(|_| Storage)?;
                    changed = true;
                    continue;
                }
                if let policy::Target::Projection {
                    agent,
                    id: target_id,
                } = &target
                {
                    let present = library.items.iter().any(|item| {
                        item.id == *target_id
                            && library.floors.permits(item)
                            && access(item, self.id)
                                .is_some_and(|(_, agents)| agents.contains(agent))
                    });
                    job.record(
                        &id,
                        job.generation,
                        &target,
                        if present {
                            policy::Observation::Present
                        } else {
                            policy::Observation::Absent
                        },
                    )
                    .map_err(|_| Storage)?;
                    changed = true;
                }
            }
        }
        if changed {
            saved = self.write_memory(&mut saved)?;
        }
        self.memory_view(&saved)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::tests::workspace;
    use super::*;
    use crate::config::TestHomeGuard;
    pub(super) fn apply(w: &Workspace, change: Value) -> Value {
        let before = w.memory().unwrap();
        let req =
            serde_json::from_value(json!({"expectedRevision":before["revision"],"change":change}))
                .unwrap();
        let after = w.edit_memory(req).unwrap();
        assert_ne!(before["revision"], after["revision"]);
        assert_eq!(w.memory().unwrap(), after);
        after
    }
    pub(in crate::services::workbench) fn add(w: &Workspace, scope: &str, text: &str) -> Value {
        let captured = apply(w, json!({"kind":"capture","text":text}));
        let entry = captured["captures"].as_array().unwrap().last().unwrap();
        apply(
            w,
            json!({"kind":"confirm","id":entry["id"],"version":entry["version"],"text":text,"scope":scope,"allowedAgents":["codex","claude-code"],"expiresAtMs":null,"ruleKey":"语气"}),
        )
    }
    #[test]
    #[serial_test::serial]
    fn memory513_file_provenance_is_never_relabelled_as_manual() {
        let root = tempfile::tempdir().unwrap();
        let _home = TestHomeGuard::set(root.path());
        let w = workspace("https://primary.invalid");
        apply(&w, json!({"kind":"capture","text":"只读文件规则"}));
        let mut state = w.load_memory().unwrap();
        let source = &mut state.library.drafts[0].capture.source;
        source.origin = Origin::Repository;
        source.locator = "AGENTS.md · 受管区段".into();
        let saved = w.write_memory(&mut state).unwrap();
        let capture = w.memory_view(&saved).unwrap()["captures"][0].clone();
        assert_eq!(capture["origin"], "repository");
        let after = apply(
            &w,
            json!({"kind":"confirm","id":capture["id"],"version":1,"text":capture["text"],"scope":"project","allowedAgents":["codex"],"expiresAtMs":null,"ruleKey":null}),
        );
        assert_eq!(after["items"][0]["origin"], "repository");
        assert_eq!(after["items"][0]["locator"], capture["locator"]);
    }
    #[test]
    #[serial_test::serial]
    fn memory513_review_and_revocation_survive_rerouting() {
        let root = tempfile::tempdir().unwrap();
        let _home = TestHomeGuard::set(root.path());
        let w = workspace("https://primary.invalid");
        assert!(w.memory().unwrap()["revision"].is_null());
        let draft = apply(
            &w,
            json!({"kind":"capture","text":"只待核对，不得进入上下文"}),
        );
        let reopened = Workspace::open(w.db.clone()).unwrap();
        assert_eq!(reopened.memory().unwrap(), draft);
        assert!(draft["items"].as_array().unwrap().is_empty());
        let initial = add(&w, "project", "用中文");
        let item = &initial["items"][0];
        assert_eq!(item["confidence"], "user_confirmed");
        let stale = || {
            serde_json::from_value(json!({"expectedRevision":initial["revision"],"change":{"kind":"withdraw","id":item["id"],"version":item["version"]}})).unwrap()
        };
        let narrowed = apply(
            &w,
            json!({"kind":"narrow","id":item["id"],"version":item["version"],"allowedAgents":["codex"]}),
        );
        assert_eq!(narrowed["items"][0]["allowedAgents"], json!(["codex"]));
        assert!(matches!(reopened.edit_memory(stale()), Err(Stale)));
        let last = &narrowed["items"][0];
        let after = apply(
            &w,
            json!({"kind":"withdraw","id":last["id"],"version":last["version"]}),
        );
        assert_eq!(after["items"], json!([]));
        assert_eq!(after["cleanupPending"], 0);
        let changed = workspace("https://primary.invalid");
        assert_eq!(changed.memory().unwrap()["items"], json!([]));
        assert!(changed.edit_memory(stale()).is_err());
    }
}
#[cfg(test)]
mod outbound {
    use super::super::{
        delivery,
        tests::{main_focus, server, workspace},
    };
    use super::*;
    use crate::config::TestHomeGuard;
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[serial_test::serial]
    async fn memory513_oversized_selection_still_allows_exclusions() {
        let root = tempfile::tempdir().unwrap();
        let _home = TestHomeGuard::set(root.path());
        let w = workspace("https://primary.invalid");
        let source = w.source().unwrap().unwrap().selection().revision;
        for _ in 0..6 {
            tests::add(&w, "project", &"字".repeat(4000));
        }
        let inspect = |excluded_ids: Value| {
            let view = w.inspect_context(serde_json::from_value(json!({"promptText":"总结","sourceRevision":source,"excludedIds":excluded_ids,"preferProject":[]})).unwrap()).unwrap();
            let decision = serde_json::from_value(
                json!({"digest":view["digest"],"excludedIds":excluded_ids,"preferProject":[]}),
            )
            .unwrap();
            let sent = w.instructions("总结", &source, Some(&decision));
            (view, sent)
        };
        let (full, denied) = inspect(json!([]));
        assert_eq!(full["blocked"], true);
        assert_eq!(full["tooLarge"], true);
        assert_eq!(full["memories"].as_array().unwrap().len(), 6);
        assert!(denied.is_err());
        let (short, allowed) = inspect(json!([full["memories"][0]["id"]]));
        assert_eq!(short["blocked"], false);
        assert_eq!(short["tooLarge"], false);
        assert_eq!(allowed.unwrap().unwrap().len(), 60008);
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[serial_test::serial]
    async fn memory513_only_reviewed_choice_can_reach_the_provider() {
        let root = tempfile::tempdir().unwrap();
        let _home = TestHomeGuard::set(root.path());
        let (url, mut seen) = server().await;
        let a = workspace(&url);
        let source = a.source().unwrap().unwrap().selection().revision;
        let personal =
            tests::add(&a, "personal", "偏好正式").get("items").unwrap()[0]["id"].clone();
        let project = tests::add(&a, "project", "项目用口语")["items"][1]["id"].clone();
        let inspect = |ctx: &Workspace, excluded_ids: Value, prefer_project: Value| {
            ctx.inspect_context(serde_json::from_value(json!({"promptText":"总结","sourceRevision":source,"excludedIds":excluded_ids,"preferProject":prefer_project})).unwrap()).unwrap()
        };
        let conflict = inspect(&a, json!([]), json!([]));
        assert_eq!(conflict["blocked"], true);
        assert_eq!(conflict["conflicts"], json!(["语气"]));
        let pref = inspect(&a, json!([]), json!(["语气"]));
        assert_eq!(pref["blocked"], false);
        let view = inspect(&a, json!([personal]), json!([]));
        let submit = |ctx: &Workspace, approval: Value| {
            ctx.submit(
                main_focus(),
                Submission {
                    request_id: Uuid::new_v4(),
                    explicit_user_dispatch: true,
                    interactive_at_ms: now(),
                    source_revision: source.clone(),
                    prompt_text: "总结".into(),
                    environment: delivery::Environment::Ready,
                    context: serde_json::from_value(approval).unwrap(),
                },
            )
        };
        assert!(submit(&a, Value::Null).is_err());
        let decision = json!({"digest":view["digest"],"excludedIds":[personal],"preferProject":[]});
        let mut altered = decision.clone();
        altered["excludedIds"] = json!([project]);
        assert!(submit(&a, altered).is_err());
        assert!(seen.try_recv().is_err());
        submit(&a, decision.clone()).unwrap();
        let body = seen.try_recv().unwrap();
        assert_eq!(body["instructions"], "项目用口语");
        assert_eq!(body["input"], "总结");
        assert!(!body.to_string().contains("偏好正式"));
        let current = a.memory().unwrap();
        a.edit_memory(serde_json::from_value(json!({"expectedRevision":current["revision"],"change":{"kind":"withdraw","id":project,"version":current["items"][1]["version"]}})).unwrap()).unwrap();
        assert!(submit(&a, decision).is_err());
        assert!(seen.try_recv().is_err());
        tests::add(&a, "project", "甲项目私有规则");
        let v = a.project(projects::Read { project_id: None }).unwrap();
        a.create(projects::Create {
            scope: a.scope,
            revision: v["current"]["revision"].as_str().unwrap().to_string(),
            name: "另一项目".into(),
            request_id: Uuid::new_v4(),
        })
        .unwrap();
        let b = Workspace::open(a.db.clone()).unwrap();
        let other = inspect(&b, json!([]), json!([]));
        assert_eq!(other["memories"].as_array().unwrap().len(), 1);
        assert!(!other.to_string().contains("甲项目"));
        assert!(!b.memory().unwrap().to_string().contains("甲项目"));
        submit(
            &b,
            json!({"digest":other["digest"],"excludedIds":[],"preferProject":[]}),
        )
        .unwrap();
        let body = seen.try_recv().unwrap();
        assert_eq!(body["instructions"], "偏好正式");
        assert!(!body.to_string().contains("甲项目"));
        assert!(seen.try_recv().is_err());
    }
}

#[cfg(test)]
mod proposal_tests;
