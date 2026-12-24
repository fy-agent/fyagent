//! The active project is native state. A switch rotates the scope even
//! when a user switches back to the same project.
use super::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Row {
    id: Uuid,
    name: String,
    updated_at_ms: u64,
    #[serde(default)]
    hidden: BTreeSet<Uuid>,
    #[serde(default)]
    next_step: Option<String>,
    #[serde(default)]
    created_by: Option<Uuid>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(super) struct Catalog {
    pub(super) selected: Uuid,
    pub(super) epoch: Option<Uuid>,
    projects: Vec<Row>,
}
type Book = store::Document<Catalog>;

fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && name.chars().count() <= 80
        && !name.chars().any(char::is_control)
}

pub(super) fn load(tenant: Uuid) -> Result<Book> {
    let mut doc = store::read::<Catalog>(&format!("{tenant}/projects")).map_err(storage)?;
    if doc.stamp.is_none() {
        doc.value.selected = tenant;
        doc.value.projects.push(Row {
            id: tenant,
            name: "我的项目".into(),
            ..Row::default()
        });
    }
    let mut ids = BTreeSet::new();
    for row in &doc.value.projects {
        if row.id.is_nil() || !ids.insert(row.id) || !name_ok(&row.name) {
            return Err(Storage);
        }
    }
    if !ids.contains(&doc.value.selected)
        || doc.value.epoch.is_some_and(|id| id.is_nil())
        || (doc.value.epoch.is_none() && doc.value.selected != tenant)
    {
        return Err(Storage);
    }
    Ok(doc)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Read {
    pub project_id: Option<Uuid>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Create {
    pub name: String,
    pub request_id: Uuid,
    pub scope: Option<Uuid>,
    pub revision: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Target {
    pub project_id: Uuid,
    pub scope: Option<Uuid>,
    pub revision: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Page {
    pub project_id: Uuid,
    pub scope: Option<Uuid>,
    pub revision: String,
    pub offset: usize,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Index {
    pub project_id: Uuid,
    pub item_id: Uuid,
    pub scope: Option<Uuid>,
    pub revision: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Next {
    pub project_id: Uuid,
    pub next_step: String,
    pub scope: Option<Uuid>,
    pub revision: String,
}

#[derive(Clone)]
pub(super) struct Outcome {
    pub id: Uuid,
    pub stamp: Uuid,
    pub rewrite: bool,
    pub completed: bool,
    pub failed: bool,
    pub reviewed: bool,
    pub at: u64,
}

struct State {
    scope: Option<Uuid>,
    book: Book,
    index: usize,
    revision: String,
    outcomes: Vec<Outcome>,
}
impl State {
    fn current(&self) -> &Row {
        &self.book.value.projects[self.index]
    }
    fn check(&self, id: Uuid, scope: Option<Uuid>, revision: &str) -> Result<()> {
        if id != self.current().id || scope != self.scope || revision != self.revision {
            return Err(Stale);
        }
        Ok(())
    }
    fn check_item(&self, req: &Index) -> Result<&Outcome> {
        self.check(req.project_id, req.scope, &req.revision)?;
        if self.current().hidden.contains(&req.item_id) {
            return Err(Stale);
        }
        self.outcomes
            .iter()
            .find(|v| v.id == req.item_id)
            .ok_or(Stale)
    }
    fn view(&self, ctx: &Workspace, export: bool) -> Result<Value> {
        self.view_page(ctx, export, 0)
    }
    fn page(&self, ctx: &Workspace, req: Page) -> Result<Value> {
        self.check(req.project_id, req.scope, &req.revision)?;
        self.view_page(ctx, false, req.offset)
    }
    fn view_page(&self, ctx: &Workspace, export: bool, offset: usize) -> Result<Value> {
        const LIMIT: usize = 500;
        if offset % LIMIT != 0 {
            return Err(Stale);
        }
        let row = self.current();
        let mut items = Vec::new();
        let mut pending = Vec::new();
        let mut latest = None;
        let mut total = 0;
        let mut has_completed = false;
        let mut at = row.updated_at_ms;
        for task in &self.outcomes {
            if task.failed && !export {
                continue;
            }
            at = at.max(task.at);
            let hidden = row.hidden.contains(&task.id);
            if !export && hidden {
                continue;
            }
            let on_page = export || (total >= offset && items.len() < LIMIT);
            total += 1;
            if task.completed && !hidden && !has_completed {
                has_completed = true;
                if on_page {
                    latest = Some(task.id);
                }
            }
            if !on_page {
                continue;
            }
            let title = if task.rewrite {
                "选区改写"
            } else {
                "工作台任务"
            };
            let (stage, evidence) = if task.failed {
                ("failed", "本机已核实请求失败")
            } else if task.completed {
                ("completed", "本机已核实完整答复")
            } else if task.reviewed {
                ("unknown", "已人工核对，但不计为已完成")
            } else {
                pending.push(json!({"id":task.id,"title":"核对上次请求的结果","atMs":task.at,"itemId":task.id,"agentId":"codex"}));
                ("unknown", "暂未核实结果，请先查看服务记录")
            };
            let mut item = json!({"id":task.id,"title":title,"stage":stage,"atMs":task.at,
                "kind":"result","taskLabel":title,"agentId":"codex","seatId":row.id,
                "evidenceNote":evidence,"openable":task.completed,"manuallyReviewed":task.reviewed});
            if export {
                item["removedFromIndex"] = json!(hidden);
            }
            items.push(item);
        }
        if offset > 0 && offset >= total {
            return Err(Stale);
        }
        let updated = (at != 0).then_some(at);
        let resume = updated.map(|at| {
            json!({"atMs":at,"lastCompletedItemId":latest,
            "nextStep":row.next_step,"source":"native","pendingCount":pending.len()})
        });
        let projects=self.book.value.projects.iter().map(|p|json!({"id":p.id,"name":p.name,
            "updatedAtMs":if p.id==row.id{updated}else{(p.updated_at_ms!=0).then_some(p.updated_at_ms)}})).collect::<Vec<_>>();
        let mut seats = Vec::new();
        if !export {
            let source = ctx.source().ok().flatten();
            let status = if source.is_some() { "ready" } else { "unknown" };
            seats.push(json!({"id":row.id,"agentId":"codex","label":"Codex","status":status,
                "modelLabel":source.as_ref().map(|s|&s.model_id),
                "billingIdentity":source.as_ref().map(|s|&s.billing_disclosure),
                "memoryScope":"不自动带入记忆","capabilities":["文本任务","选区改写"],"pendingCount":pending.len()}));
        }
        let current = json!({"id":row.id,"name":row.name,"revision":self.revision,"updatedAtMs":updated,
            "resume":resume,"items":items,"pendingItems":pending,"seats":seats});
        if export {
            return Ok(current);
        }
        let mut response = json!({"scope":self.scope,"projects":projects,"current":current});
        if total > LIMIT {
            response["historyTruncated"] = json!(true);
            response["historyPage"] = json!({"offset":offset,"limit":LIMIT,"total":total});
        }
        Ok(response)
    }
}

impl Workspace {
    pub(super) fn handoff_history(&self) -> Result<(String, Vec<Outcome>)> {
        let state = self.read_state()?;
        let records = state
            .outcomes
            .iter()
            .filter(|item| {
                item.completed && !item.failed && !state.current().hidden.contains(&item.id)
            })
            .cloned()
            .collect();
        Ok((state.revision, records))
    }
    /// The database incarnation alone cannot detect switching projects,
    /// including a round trip to the same project with a fresh scope.
    pub(super) fn checked_project_book(&self) -> Result<Book> {
        let book = load(self.tenant)?;
        if book.value.selected != self.id
            || Some(Self::scope_id(self.route, book.value.epoch)) != self.scope
            || !self.active()
        {
            return Err(Stale);
        }
        Ok(book)
    }

    pub(super) fn active_project_name(&self) -> Result<String> {
        self.checked_project_book()?
            .value
            .projects
            .into_iter()
            .find(|row| row.id == self.id)
            .map(|row| row.name)
            .ok_or(Stale)
    }
    fn read_state(&self) -> Result<State> {
        let book = self.checked_project_book()?;
        let index = book
            .value
            .projects
            .iter()
            .position(|row| row.id == self.id)
            .ok_or(Stale)?;
        let mut outcomes = self.outcomes()?;
        outcomes.sort_by_key(|item| std::cmp::Reverse((item.at, item.id)));
        let mut digest = Sha256::new();
        digest.update(self.id.as_bytes());
        digest.update(self.route.as_bytes());
        digest.update(book.stamp.unwrap_or_default().as_bytes());
        for item in &outcomes {
            digest.update(item.id.as_bytes());
            digest.update(item.stamp.as_bytes());
            digest.update([item.completed as u8, item.failed as u8, item.reviewed as u8]);
        }
        let revision = format!("{:x}", digest.finalize());
        Ok(State {
            scope: self.scope,
            book,
            index,
            revision,
            outcomes,
        })
    }
    fn commit(&self, state: State) -> Result<Value> {
        self.anchor()?;
        let book = state.book;
        let next = store::write(
            &format!("{}/projects", self.tenant),
            book.stamp,
            &book.value,
            || self.active(),
        )
        .map_err(storage)?;
        let selected = Self::open(self.db.clone())?;
        let saved = selected.read_state()?;
        if saved.book.stamp != Some(next)
            || selected.id != book.value.selected
            || selected.scope != Some(Self::scope_id(self.route, book.value.epoch))
        {
            return Err(Stale);
        }
        if self.scope != selected.scope {
            focus_changed()
        }
        saved.view(&selected, false)
    }
    pub(crate) fn project(&self, req: Read) -> Result<Value> {
        if req.project_id.is_some_and(|id| self.id != id) {
            return Err(Stale);
        }
        self.read_state()?.view(self, false)
    }
    pub(crate) fn history_page(&self, req: Page) -> Result<Value> {
        self.read_state()?.page(self, req)
    }
    pub(crate) fn create(&self, req: Create) -> Result<Value> {
        let mut state = self.read_state()?;
        let name = req.name.trim();
        if !name_ok(name) || req.request_id.get_version_num() != 4 {
            return Err(UnsafeInput);
        }
        if let Some(row) = state
            .book
            .value
            .projects
            .iter()
            .find(|p| p.created_by == Some(req.request_id))
        {
            if row.name != name || row.id != self.id {
                return Err(Stale);
            }
            return state.view(self, false);
        }
        state.check(self.id, req.scope, &req.revision)?;
        let id = Uuid::new_v4();
        let book = &mut state.book.value;
        if book.projects.len() >= 500 {
            return Err(TooLong);
        }
        if book.projects.iter().any(|p| p.name == name) {
            return Err(Stale);
        }
        book.projects.push(Row {
            id,
            name: name.to_owned(),
            created_by: Some(req.request_id),
            updated_at_ms: now(),
            ..Row::default()
        });
        book.selected = id;
        book.epoch = Some(Uuid::new_v4());
        self.commit(state)
    }
    pub(crate) fn select(&self, req: Target) -> Result<Value> {
        let mut state = self.read_state()?;
        state.check(self.id, req.scope, &req.revision)?;
        if !state
            .book
            .value
            .projects
            .iter()
            .any(|p| p.id == req.project_id)
        {
            return Err(Stale);
        }
        if self.id == req.project_id {
            return state.view(self, false);
        }
        state.book.value.selected = req.project_id;
        state.book.value.epoch = Some(Uuid::new_v4());
        self.commit(state)
    }
    pub(crate) fn remove(&self, req: Index) -> Result<Value> {
        let mut state = self.read_state()?;
        let item = state.check_item(&req)?;
        if !item.completed && !item.reviewed {
            return Err(PendingVerification);
        }
        let row = &mut state.book.value.projects[state.index];
        row.hidden.insert(req.item_id);
        row.updated_at_ms = now();
        let mut view = self.commit(state)?;
        if !self.read_state()?.current().hidden.contains(&req.item_id) {
            return Err(PendingVerification);
        }
        view["removedItemId"] = json!(req.item_id);
        Ok(view)
    }
    pub(crate) fn set_next(&self, req: Next) -> Result<Value> {
        let mut state = self.read_state()?;
        state.check(req.project_id, req.scope, &req.revision)?;
        let text = req.next_step.trim();
        if text.is_empty() || text.chars().count() > 400 || text.contains('\0') {
            return Err(UnsafeInput);
        }
        let row = &mut state.book.value.projects[state.index];
        row.next_step = Some(text.to_owned());
        row.updated_at_ms = now();
        self.commit(state)
    }
    pub(crate) fn open_item(&self, req: Index) -> Result<Value> {
        let state = self.read_state()?;
        let task = state.check_item(&req)?;
        if !task.completed {
            return Err(PendingVerification);
        }
        let text = self.outcome_text(task.id, task.stamp)?;
        Ok(json!({"projectId":self.id,"itemId":task.id,"outputText":text}))
    }
    pub(crate) fn export_history(&self, req: &Target) -> Result<Vec<u8>> {
        let state = self.read_state()?;
        state.check(req.project_id, req.scope, &req.revision)?;
        serde_json::to_vec_pretty(&state.view(self, true)?).map_err(|_| Storage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[serial_test::serial]
    fn project511_keep_history_exportable_when_recent_items_overflow() {
        let root = tempfile::tempdir().unwrap();
        let _home = crate::config::TestHomeGuard::set(root.path());
        let ctx = super::super::tests::workspace("https://primary.invalid");
        let mut state = ctx.read_state().unwrap();
        for i in 0..2002 {
            state.outcomes.push(Outcome {
                id: Uuid::new_v4(),
                stamp: Uuid::new_v4(),
                rewrite: false,
                completed: i >= 501,
                failed: false,
                reviewed: false,
                at: now() - i,
            });
        }
        let v = state.view(&ctx, false).unwrap();
        assert_eq!(v["current"]["items"].as_array().unwrap().len(), 500);
        assert_eq!(
            v["historyPage"],
            json!({"offset":0,"limit":500,"total":2002})
        );
        assert_eq!(v["current"]["items"][0]["manuallyReviewed"], false);
        assert_eq!(v["current"]["pendingItems"].as_array().unwrap().len(), 500);
        assert_eq!(v["historyTruncated"], true);
        let page = |offset| Page {
            project_id: ctx.id,
            scope: ctx.scope,
            revision: state.revision.clone(),
            offset,
        };
        let next = state.page(&ctx, page(500)).unwrap();
        assert_eq!(next["current"]["pendingItems"].as_array().unwrap().len(), 1);
        assert_eq!(
            next["current"]["resume"]["lastCompletedItemId"],
            state.outcomes[501].id.to_string()
        );
        let tail = state.page(&ctx, page(2000)).unwrap();
        assert_eq!(tail["current"]["items"].as_array().unwrap().len(), 2);
        assert_eq!(
            tail["current"]["items"][1]["id"],
            state.outcomes[2001].id.to_string()
        );
        assert!(tail["current"]["resume"]["lastCompletedItemId"].is_null());
        for offset in [499, 2500, usize::MAX] {
            assert!(matches!(state.page(&ctx, page(offset)), Err(Stale)));
        }
        let mut stale = page(500);
        stale.revision.push('x');
        assert!(matches!(state.page(&ctx, stale), Err(Stale)));
        let export = state.view(&ctx, true).unwrap();
        assert_eq!(export["items"].as_array().unwrap().len(), 2002);
        assert_eq!(export["pendingItems"].as_array().unwrap().len(), 501);
    }
    #[test]
    #[serial_test::serial]
    fn project511_full_catalog_never_commits_an_unreadable_project() {
        let root = tempfile::tempdir().unwrap();
        let _home = crate::config::TestHomeGuard::set(root.path());
        let ctx = super::super::tests::workspace("https://primary.invalid");
        let mut state = ctx.read_state().unwrap();
        for i in 1..500 {
            state.book.value.projects.push(Row {
                id: Uuid::new_v4(),
                name: format!("项目{i}"),
                ..Default::default()
            });
        }
        ctx.commit(state).unwrap();
        let before = ctx.read_state().unwrap();
        let res = ctx.create(Create {
            name: "501".into(),
            request_id: Uuid::new_v4(),
            scope: ctx.scope,
            revision: before.revision,
        });
        assert!(res.is_err());
        assert_eq!(ctx.read_state().unwrap().book.stamp, before.book.stamp);
    }
}
