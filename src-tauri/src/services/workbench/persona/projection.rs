//! Only a verified managed section belongs to us. Keep the other bytes in
//! the pinned file, including comments, BOM and the user's newline convention.
use super::*;

#[derive(Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
struct Image {
    body: Option<String>,
    sources: Vec<(Uuid, u64)>,
    // The file did not exist before this sequence of publications.
    created: bool,
}
#[derive(Clone, Deserialize, Serialize)]
struct UndoPoint {
    receipt: Uuid,
    previous: Image,
    #[serde(default)]
    removed_file: bool,
}

#[derive(Clone, Deserialize, Serialize)]
struct Pending {
    next: Image,
    undo: Option<UndoPoint>,
    digest: Option<[u8; 32]>,
    stage: Option<RuleStage>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct History {
    current: Image,
    undo: Option<UndoPoint>,
    pending: Option<Pending>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Link {
    path: PathBuf,
    parent: Identity,
    root: Option<PathBuf>,
    instances: BTreeMap<App, String>,
    history: History,
}
#[derive(Default, Deserialize, Serialize)]
struct Ledger {
    links: Vec<Link>,
    latest: Option<Uuid>,
}

type Book = store::Document<Ledger>;

#[derive(PartialEq, Eq)]
pub(super) struct Prepared {
    view: FileResult,
    path: PathBuf,
    parent: Option<Identity>,
    instances: BTreeMap<App, String>,
    desired: Image,
    version: Option<Uuid>,
    existed: bool,
}

fn native<T>(f: impl FnOnce() -> std::result::Result<T, crate::error::AppError>) -> Result<T> {
    change_snapshot::as_user(f).map_err(storage)
}
fn path_of(path: &Path) -> Result<PathBuf> {
    native(|| {
        config::validate_user_file_path(path)?;
        Ok(config::resolved_parent(
            path.parent()
                .ok_or_else(|| crate::error::AppError::Config("路径不可用".into()))?,
        )?
        .join(
            path.file_name()
                .ok_or_else(|| crate::error::AppError::Config("文件名不可用".into()))?,
        ))
    })
}
fn current(path: &Path) -> Result<(Option<Identity>, Option<Vec<u8>>)> {
    if !native(|| {
        path.parent()
            .ok_or_else(|| crate::error::AppError::Config("路径不可用".into()))?
            .try_exists()
            .map_err(|e| crate::error::AppError::io(path, e))
    })? {
        return Ok((None, None));
    }
    let (_, id, bytes) = native(|| ExportDestination::capture_rules(path))?;
    Ok((Some(id), bytes))
}

fn observe(raw: Option<&[u8]>) -> Result<Option<String>> {
    let preview = block::preview_persona(raw, Request::Bind { proposed: b"probe" })
        .map_err(|_| UnsafeInput)?;
    preview
        .managed()
        .map(|body| {
            let text = std::str::from_utf8(body).map_err(|_| UnsafeInput)?;
            if privacy::sensitive(text) || text.len() > 512 * 1024 {
                return Err(UnsafeInput);
            }
            Ok(text.to_owned())
        })
        .transpose()
}

fn render(raw: Option<&[u8]>, base: Option<&str>, desired: Option<&str>) -> Result<block::Applied> {
    let (request, consent) = match (base, desired) {
        (None, None) => {
            return Ok(block::Applied {
                next: None,
                base: None,
            })
        }
        (None, Some(text)) => (
            Request::Bind {
                proposed: text.as_bytes(),
            },
            Consent::Bind,
        ),
        (Some(old), Some(text)) => (
            Request::Sync {
                base: Some(old.as_bytes()),
                proposed: text.as_bytes(),
            },
            Consent::Sync,
        ),
        (Some(old), None) => (
            Request::Withdraw {
                base: Some(old.as_bytes()),
            },
            Consent::Withdraw,
        ),
    };
    let plan = block::preview_persona(raw, request).map_err(|_| UnsafeInput)?;
    let applied = plan
        .apply(Target::Agents, raw, consent)
        .map_err(|_| Stale)?;
    if applied
        .next
        .as_ref()
        .is_some_and(|next| next.len() > 1024 * 1024)
    {
        return Err(TooLong);
    }
    Ok(applied)
}

impl History {
    // A crash never authorizes another write. Reconcile only byte-for-byte
    // evidence of the published image, or keep the old verified baseline.
    fn observed(&self, raw: Option<&[u8]>) -> Self {
        let mut state = self.clone();
        if let Some(p) = state.pending.take() {
            if p.digest == raw.map(|b| Sha256::digest(b).into()) {
                state.current = p.next;
                state.undo = p.undo;
            }
        }
        state
    }
}

impl Image {
    fn compose(docs: &[Document], apps: &[App]) -> Self {
        let mut sources = Vec::new();
        let mut bodies = Vec::new();
        for d in docs
            .iter()
            .filter(|d| d.targets.iter().any(|a| apps.contains(a)))
        {
            sources.push((d.id, d.version));
            bodies.push(d.text());
        }
        Self {
            body: (!bodies.is_empty()).then(|| bodies.join("\n\n")),
            sources,
            created: false,
        }
    }
}

fn inspect(item: &mut Prepared, link: Option<&Link>, undo: Option<Uuid>) -> Result<()> {
    let (parent, raw) = current(&item.path)?;
    item.parent = parent;
    item.existed = raw.is_some();
    let bytes = raw.as_deref();
    let live = observe(bytes)?;
    item.view.before = live.clone().unwrap_or_default();
    let history = link.map(|l| l.history.observed(bytes)).unwrap_or_default();
    if let Some(receipt) = undo {
        let point = history.undo.filter(|p| p.receipt == receipt).ok_or(Stale)?;
        if point.removed_file && item.existed {
            return Err(Stale);
        }
        item.desired = point.previous;
    }
    item.view.document_ids = item.desired.sources.iter().map(|(id, _)| *id).collect();
    item.view.after = item.desired.body.clone().unwrap_or_default();
    let changed_parent = link.is_some_and(|l| Some(l.parent) != parent);
    let changed_instance = link.is_some_and(|l| {
        l.instances
            .iter()
            .any(|(a, id)| item.instances.get(a) != Some(id))
    });
    let drift = history.current.body != live;
    // Undo is always pinned. Forward publication may rebind a confirmed
    // destination, never with an old token or over different external text.
    if undo.is_some() && (changed_parent || changed_instance || drift) {
        return Err(Stale);
    }
    let applied = render(bytes, live.as_deref(), item.desired.body.as_deref())?;
    let adopt = drift && live.is_some();
    if adopt && (link.is_none() || applied.next.is_some()) {
        return Err(Stale);
    }
    item.desired.body = applied
        .base
        .map(|b| String::from_utf8(b).map_err(|_| UnsafeInput))
        .transpose()?;
    item.view.after = item.desired.body.clone().unwrap_or_default();
    if undo.is_none() {
        item.desired.created = item.desired.body.is_some()
            && (bytes.is_none() || (!drift && !changed_parent && history.current.created));
    }
    item.view.status = if applied.next.is_none() && !adopt {
        Status::Unchanged
    } else {
        Status::Ready
    };
    Ok(())
}

impl Workspace {
    // Historical evidence only: do not scan, or silently rebind, files when
    // opening the library. Preview remains the live check for each target.
    pub(super) fn publications(
        &self,
        scope: Scope,
        documents: &[Document],
    ) -> Result<(Option<Uuid>, Vec<Publication>)> {
        let ledger = store::read::<Ledger>(&self.ledger_key(scope))
            .map_err(storage)?
            .value;
        let last = ledger.latest.filter(|id| {
            ledger
                .links
                .iter()
                .any(|l| l.history.undo.as_ref().is_some_and(|u| u.receipt == *id))
        });
        let mut recorded = BTreeMap::<(Uuid, u64), BTreeSet<App>>::new();
        for link in ledger
            .links
            .iter()
            .filter(|link| link.history.pending.is_none())
        {
            for source in &link.history.current.sources {
                recorded
                    .entry(*source)
                    .or_default()
                    .extend(link.instances.keys().copied());
            }
        }
        let rows = documents
            .iter()
            .filter_map(|doc| {
                let apps = recorded.get(&(doc.id, doc.version))?;
                let targets: Vec<_> = doc
                    .targets
                    .iter()
                    .copied()
                    .filter(|a| apps.contains(a))
                    .collect();
                (!targets.is_empty()).then_some(Publication {
                    id: doc.id,
                    targets,
                })
            })
            .collect();
        Ok((last, rows))
    }
    fn ledger_key(&self, scope: Scope) -> String {
        format!("{}/projections", self.persona_key(scope))
    }
    fn prepare_files(
        &self,
        state: &State,
        root: Option<&Path>,
        targets: &[App],
        resolver: Resolver,
        book: &Book,
        undo: Option<(&Link, Uuid)>,
    ) -> Result<Vec<Prepared>> {
        if targets.is_empty() {
            return Err(UnsafeInput);
        }
        validate_targets(targets)?;
        if (state.scope == Scope::Project) != root.is_some() {
            return Err(UnsafeInput);
        }
        let mut groups: BTreeMap<PathBuf, BTreeMap<App, String>> = BTreeMap::new();
        let mut missing_by_path: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
        let mut files = Vec::new();
        let selected_root = root
            .map(|dir| native(|| config::resolved_parent(dir)))
            .transpose()?;
        for app in targets {
            let destination =
                resolver(*app, root).and_then(|dest| Ok((path_of(&dest.path)?, dest)));
            let Ok((mut path, dest)) = destination else {
                // An unavailable configuration must not silently redirect this
                // reader or prevent the other independent results from appearing.
                let view = FileResult {
                    targets: vec![*app],
                    instance: String::new(),
                    path: String::new(),
                    status: Status::Failed,
                    before: String::new(),
                    after: String::new(),
                    document_ids: Image::compose(&state.documents, &[*app])
                        .sources
                        .into_iter()
                        .map(|s| s.0)
                        .collect(),
                    missing: vec![],
                    install_prompt: None,
                    started_ms: None,
                    elapsed_ms: None,
                };
                files.push(Prepared {
                    view,
                    path: PathBuf::new(),
                    parent: None,
                    instances: BTreeMap::new(),
                    desired: Image::default(),
                    version: book.stamp,
                    existed: false,
                });
                continue;
            };
            // Removing our last native OMP section may cause OMP to fall
            // back to an existing project AGENTS.md. Only restore the exact
            // deleted file. Never redirect this undo to the fallback.
            if let (App::Omp, Some((pin, receipt)), Some(dir)) = (app, undo, selected_root.as_ref())
            {
                if pin.path != path
                    && pin.path == dir.join(".omp/AGENTS.md")
                    && pin.instances.get(app) == Some(&dest.instance)
                    && pin
                        .history
                        .observed(None)
                        .undo
                        .is_some_and(|point| point.receipt == receipt && point.removed_file)
                {
                    path = path_of(&pin.path)?;
                    if path != pin.path {
                        return Err(Stale);
                    }
                }
            }
            if let Some(dir) = selected_root.as_ref() {
                if !path.starts_with(dir) || dir.parent().is_none() {
                    return Err(UnsafeInput);
                }
                for product in [App::Codex, App::Opencode, App::Omp] {
                    if let Ok(personal) = resolver(product, None) {
                        if path_of(&personal.path).as_ref() == Ok(&path) {
                            return Err(UnsafeInput);
                        }
                    }
                }
            }
            groups
                .entry(path.clone())
                .or_default()
                .insert(*app, dest.instance);
            missing_by_path
                .entry(path)
                .or_default()
                .extend(dest.missing);
        }
        for (path, mut instances) in groups {
            let link = book.value.links.iter().find(|l| l.path == path);
            // A shared project AGENTS.md has only one publication. A later
            // update for one reader must not drop the other reader's entries.
            if let Some(l) = link {
                for &app in l.instances.keys() {
                    if instances.contains_key(&app) {
                        continue;
                    }
                    if let Ok(other) = resolver(app, root) {
                        if path_of(&other.path).as_ref() == Ok(&path) {
                            instances.insert(app, other.instance);
                        }
                    }
                }
            }
            let apps = instances.keys().copied().collect::<Vec<_>>();
            let mut missing = missing_by_path.remove(&path).unwrap_or_default();
            // Undo restores the same pinned file even after a CLI was removed.
            if undo.is_some() {
                missing.clear();
            }
            missing.sort();
            missing.dedup();
            let install_prompt=(!missing.is_empty()).then(||format!("请只安装并验证以下软件及其运行环境：{}。不要修改个人设置、项目规则、账号、工具或记忆。安装好后请停止，我会回到芙柚重新检查。",missing.join("、")));
            let desired = Image::compose(&state.documents, &apps);
            let view = FileResult {
                targets: apps,
                instance: instances.values().cloned().collect::<Vec<_>>().join(", "),
                path: config::display_user_path(&path),
                status: Status::Failed,
                before: String::new(),
                after: desired.body.clone().unwrap_or_default(),
                document_ids: desired.sources.iter().map(|(id, _)| *id).collect(),
                missing,
                install_prompt,
                started_ms: None,
                elapsed_ms: None,
            };
            let mut item = Prepared {
                view,
                path,
                parent: None,
                instances,
                desired,
                version: book.stamp,
                existed: false,
            };
            if undo.is_none() && !item.view.missing.is_empty() {
                item.view.status = Status::Incomplete;
            } else if let Err(error) = inspect(&mut item, link, undo.map(|(_, id)| id)) {
                item.view.status = if matches!(error, Stale | UnsafeInput) {
                    Status::Conflict
                } else {
                    Status::Failed
                };
            }
            files.push(item);
        }
        Ok(files)
    }

    pub(crate) fn persona_preview(
        &self,
        request: Preview,
        root: Option<PathBuf>,
    ) -> Result<(Option<Plan>, Report)> {
        self.plan_persona(request, root, resolve)
    }
    fn plan_persona(
        &self,
        request: Preview,
        root: Option<PathBuf>,
        resolver: Resolver,
    ) -> Result<(Option<Plan>, Report)> {
        let Preview {
            scope,
            revision,
            targets,
        } = request;
        let state = self.persona_read(scope)?;
        if revision != state.revision {
            return Err(Stale);
        }
        let book = store::read::<Ledger>(&self.ledger_key(scope)).map_err(storage)?;
        let files = self.prepare_files(&state, root.as_deref(), &targets, resolver, &book, None)?;
        let token = files
            .iter()
            .any(|f| f.view.status == Status::Ready)
            .then(Uuid::new_v4);
        let report = Report {
            scope,
            revision,
            token,
            receipt: None,
            files: files.iter().map(|f| f.view.clone()).collect(),
        };
        let plan = token.map(|token| Plan {
            token,
            scope,
            revision,
            root,
            targets,
            expires: Instant::now() + Duration::from_secs(300),
            files,
        });
        Ok((plan, report))
    }
}

impl Workspace {
    fn publish_persona(
        &self,
        key: &str,
        book: &mut Book,
        file: &Prepared,
        root: Option<&Path>,
        receipt: Option<Uuid>,
        mut emit: impl FnMut(Stage),
    ) -> Result<Status> {
        let path = &file.path;
        if path_of(path)? != *path || !self.active() {
            return Err(Stale);
        }
        if file.parent.is_none() {
            native(|| {
                Parent::open(
                    path.parent()
                        .ok_or_else(|| crate::error::AppError::Config("路径不可用".into()))?,
                    true,
                )
            })?;
        }
        let (dest, parent, raw) = native(|| ExportDestination::capture_rules(path))?;
        if !dest.allows_rule_write()
            || file.parent.is_some_and(|id| id != parent)
            || file.existed != raw.is_some()
        {
            return Err(Stale);
        }
        let bytes = raw.as_deref();
        let live = observe(bytes)?;
        let index = if let Some(i) = book.value.links.iter().position(|l| l.path == *path) {
            i
        } else {
            book.value.links.push(Link {
                path: path.clone(),
                parent,
                root: root.map(Path::to_path_buf),
                instances: file.instances.clone(),
                history: History::default(),
            });
            book.value.links.len() - 1
        };
        let link = &mut book.value.links[index];
        let mut previous = link.history.observed(bytes);
        if live.as_deref().unwrap_or_default() != file.view.before
            || (receipt.is_none()
                && (link.parent != parent
                    || link.instances != file.instances
                    || previous.current.body != live))
        {
            return Err(Stale);
        }
        let output = render(bytes, live.as_deref(), file.desired.body.as_deref())?;
        if previous.current.body != live && live.is_some() && output.next.is_some() {
            return Err(Stale);
        }
        if link.parent == parent {
            if let Some(stage) = link.history.pending.as_ref().and_then(|p| p.stage.as_ref()) {
                native(|| dest.clear_rule_stage(stage))?;
            }
        } else {
            previous.current.created = false;
        }
        if receipt.is_some() {
            link.parent = parent;
            link.root = root.map(Path::to_path_buf);
        }
        link.instances = file.instances.clone();
        let Some(next) = output.next else {
            // The user aligned the stored documents with an external edit.
            // Confirm just the new baseline, without a write or an undo receipt.
            if receipt.is_none() || live.is_none() || live != file.desired.body {
                return Err(Stale);
            }
            link.history = History {
                current: file.desired.clone(),
                ..Default::default()
            };
            book.stamp = Some(
                store::write(key, book.stamp, &book.value, || self.active()).map_err(storage)?,
            );
            return Ok(Status::Unchanged);
        };
        if live.is_none() {
            // A section that was removed outside FyAgent must stay absent
            // when this fresh binding is undone.
            previous = History::default();
        }
        let remove = previous.current.created && next.is_empty() && file.desired.body.is_none();
        let expected = (!remove).then_some(next.as_slice());
        let undo = receipt.map(|receipt| UndoPoint {
            receipt,
            previous: previous.current.clone(),
            removed_file: remove,
        });
        link.history = previous;
        link.history.pending = Some(Pending {
            next: file.desired.clone(),
            undo,
            digest: expected.map(|b| Sha256::digest(b).into()),
            stage: None,
        });
        // Journal the exact postimage before rename. Staging belongs to the
        // same protected database as the source, never to a sibling backup.
        let mut persist = |stage: Option<RuleStage>| {
            if let Some(pending) = book.value.links[index].history.pending.as_mut() {
                pending.stage = stage;
            }
            book.stamp = Some(store::write(key, book.stamp, &book.value, || {
                self.active()
            })?);
            Ok(())
        };
        emit(Stage::Writing);
        if remove {
            persist(None).map_err(storage)?;
            native(|| dest.remove_owned_rules())?;
        } else {
            let result = native(|| Ok(dest.publish_rules(&next, |stage| persist(Some(stage)))))?;
            if result.is_err() {
                return Err(PendingVerification);
            }
        }
        emit(Stage::Checking);
        let (directory, reread) = current(path)?;
        if directory != Some(parent)
            || reread.as_deref() != expected
            || observe(reread.as_deref())? != file.desired.body
        {
            return Err(PendingVerification);
        }
        let link = &mut book.value.links[index];
        link.history = link.history.observed(reread.as_deref());
        if let Some(id) = receipt {
            book.value.latest = Some(id);
        }
        book.stamp =
            Some(store::write(key, book.stamp, &book.value, || self.active()).map_err(storage)?);
        Ok(if receipt.is_some() {
            Status::Written
        } else {
            Status::Undone
        })
    }

    fn publish_one(
        &self,
        scope: Scope,
        root: Option<&Path>,
        file: &Prepared,
        receipt: Option<Uuid>,
        emit: impl Fn(Stage),
    ) -> Status {
        let key = self.ledger_key(scope);
        let mut publishing = false;
        let mut progress = |stage| {
            if stage == Stage::Writing {
                publishing = true;
            }
            emit(stage);
        };
        // Reload for each target. One failed journal must never be committed
        // when processing the next independently confirmed destination.
        let action = store::read::<Ledger>(&key)
            .map_err(storage)
            .and_then(|mut book| {
                self.publish_persona(&key, &mut book, file, root, receipt, &mut progress)
            });
        match action {
            Ok(status) => status,
            Err(Stale) => Status::Conflict,
            Err(_) if publishing && receipt.is_some() => Status::Unverified,
            Err(_) => Status::Failed,
        }
    }

    pub(crate) fn persona_apply(
        &self,
        plan: Plan,
        control: &Control,
        notify: impl Fn(progress::Progress),
    ) -> Result<Report> {
        let run = Run::new(plan.token, control, &notify);
        self.apply_observed(plan, resolve, &run)
    }

    #[cfg(test)]
    fn apply_with(&self, plan: Plan, resolver: Resolver) -> Result<Report> {
        let control = Control::default();
        control.arm(Some(plan.token));
        let run = Run::new(plan.token, &control, &|_| {});
        self.apply_observed(plan, resolver, &run)
    }

    fn apply_observed(&self, plan: Plan, resolver: Resolver, run: &Run<'_>) -> Result<Report> {
        let _transaction = change_snapshot::transaction_lock().map_err(storage)?;
        let _prompts = crate::services::prompt::prompt_mutation_lock();
        let _restore = crate::services::database_restore::restore_mutex()
            .try_lock()
            .map_err(|_| Stale)?;
        let Plan {
            scope,
            revision,
            root,
            targets,
            files: reviewed,
            ..
        } = plan;
        let state = self.persona_read(scope)?;
        if revision != state.revision {
            return Err(Stale);
        }
        let book = store::read::<Ledger>(&self.ledger_key(scope)).map_err(storage)?;
        let mut files =
            self.prepare_files(&state, root.as_deref(), &targets, resolver, &book, None)?;
        // Never authorize a newly available dependency, changed scope or
        // replacement directory with the previous confirmation.
        for file in &mut files {
            if file.view.status == Status::Ready && !reviewed.contains(file) {
                file.view.status = Status::Conflict;
            }
        }
        // Each event indexes the exact preview. Never attach progress to a
        // different document when a resolver splits or reorders destinations.
        if files.len() != reviewed.len()
            || files
                .iter()
                .zip(&reviewed)
                .any(|(file, old)| file.view.targets != old.view.targets)
        {
            return Err(Stale);
        }
        let id = Uuid::new_v4();
        for (index, file) in files.iter_mut().enumerate() {
            let start = run.now();
            file.view.started_ms = Some(start);
            if file.view.status == Status::Ready {
                file.view.status = if run.stopped() {
                    Status::Stopped
                } else {
                    run.emit(index, Stage::Reading);
                    if run.stopped() {
                        Status::Stopped
                    } else {
                        self.publish_one(scope, root.as_deref(), file, Some(id), |stage| {
                            run.emit(index, stage)
                        })
                    }
                };
            }
            file.view.elapsed_ms = Some(run.now() - start);
            match file.view.status {
                Status::Written | Status::Unchanged => run.emit(index, Stage::Verified),
                Status::Stopped => (),
                _ => run.emit(index, Stage::Failed),
            }
        }

        if run.seal() {
            // Keep the transaction locks. Roll back only our own verified
            // postimages, in reverse order. A fresh external edit wins.
            for (index, file) in files.iter_mut().enumerate().rev() {
                if !matches!(file.view.status, Status::Written | Status::Unverified) {
                    continue;
                }
                run.emit(index, Stage::Restoring);
                let restored = self
                    .restore_one(&state, &file.path, id, resolver, &book)
                    .is_ok();
                file.view.status = if restored {
                    Status::Restored
                } else {
                    Status::Unverified
                };
                file.view.elapsed_ms = Some(
                    run.now()
                        .saturating_sub(file.view.started_ms.unwrap_or_default()),
                );
                run.emit(
                    index,
                    if restored {
                        Stage::Restored
                    } else {
                        Stage::Failed
                    },
                );
            }
        } else {
            run.emit(0, Stage::Finalizing);
            // The first file may have changed while publishing a later one.
            let final_book = store::read::<Ledger>(&self.ledger_key(scope)).ok();
            for (index, file) in files.iter_mut().enumerate() {
                if !matches!(file.view.status, Status::Written | Status::Unchanged) {
                    continue;
                }
                let expected = &file.desired.body;
                let link = final_book
                    .as_ref()
                    .and_then(|b| b.value.links.iter().find(|l| l.path == file.path));
                let valid = current(&file.path).is_ok_and(|(parent, raw)| {
                    let identity = if file.view.status == Status::Written {
                        link.is_some_and(|l| {
                            Some(l.parent) == parent
                                && l.history.undo.as_ref().is_some_and(|p| p.receipt == id)
                                && l.history.current.body == *expected
                        })
                    } else {
                        file.parent == parent
                    };
                    identity && observe(raw.as_deref()).is_ok_and(|body| body == *expected)
                });
                if !valid {
                    file.view.status = if file.view.status == Status::Written {
                        Status::Unverified
                    } else {
                        Status::Conflict
                    };
                    run.emit(index, Stage::Failed);
                }
            }
        }
        let receipt = files
            .iter()
            .any(|f| f.view.status == Status::Written)
            .then_some(id)
            .or_else(|| {
                self.publications(scope, &[])
                    .ok()
                    .and_then(|(last, _)| last)
                    .filter(|r| *r == id)
            });
        Ok(Report {
            scope,
            revision,
            files: files.into_iter().map(|f| f.view).collect(),
            receipt,
            token: None,
        })
    }

    fn restore_one(
        &self,
        state: &State,
        path: &Path,
        id: Uuid,
        resolver: Resolver,
        before: &Book,
    ) -> Result<()> {
        let key = self.ledger_key(state.scope);
        let book = store::read::<Ledger>(&key).map_err(storage)?;
        let link = book
            .value
            .links
            .iter()
            .find(|l| l.path == path)
            .ok_or(Stale)?;
        let file = self.prepare_undo(state, link, id, resolver, &book)?;
        if file.view.status != Status::Ready
            || self.publish_one(state.scope, None, &file, None, |_| {}) != Status::Undone
        {
            return Err(PendingVerification);
        }
        // Cancelling a new batch must leave the preceding undo available.
        let mut restored = store::read::<Ledger>(&key).map_err(storage)?;
        let restored_link = restored
            .value
            .links
            .iter_mut()
            .find(|l| l.path == path)
            .ok_or(Stale)?;
        if let Some(old) = before.value.links.iter().find(|l| l.path == path) {
            if old.parent == restored_link.parent
                && old.instances == restored_link.instances
                && old.history.current == restored_link.history.current
                && old.history.pending.is_none()
            {
                restored_link.history.undo = old.history.undo.clone();
            }
        }
        if !restored
            .value
            .links
            .iter()
            .any(|l| l.history.undo.as_ref().is_some_and(|p| p.receipt == id))
        {
            restored.value.latest = before.value.latest;
        }
        store::write(&key, restored.stamp, &restored.value, || self.active()).map_err(storage)?;
        Ok(())
    }

    fn prepare_undo(
        &self,
        state: &State,
        link: &Link,
        receipt: Uuid,
        resolver: Resolver,
        book: &Book,
    ) -> Result<Prepared> {
        let apps = link.instances.keys().copied().collect::<Vec<_>>();
        let mut prepared = self.prepare_files(
            state,
            link.root.as_deref(),
            &apps,
            resolver,
            book,
            Some((link, receipt)),
        )?;
        if prepared.len() != 1
            || prepared[0].path != link.path
            || prepared[0].instances != link.instances
        {
            return Err(Stale);
        }
        Ok(prepared.remove(0))
    }

    pub(crate) fn persona_undo(&self, request: Undo) -> Result<Report> {
        self.undo_with(request, resolve)
    }
    fn undo_with(&self, request: Undo, resolver: Resolver) -> Result<Report> {
        let _transaction = change_snapshot::transaction_lock().map_err(storage)?;
        let _prompts = crate::services::prompt::prompt_mutation_lock();
        let _restore = crate::services::database_restore::restore_mutex()
            .try_lock()
            .map_err(|_| Stale)?;
        let Undo { scope, receipt } = request;
        let state = self.persona_read(scope)?;
        let book = store::read::<Ledger>(&self.ledger_key(scope)).map_err(storage)?;
        let mut files = Vec::new();
        for link in &book.value.links {
            let h = &link.history;
            if !h.undo.as_ref().is_some_and(|p| p.receipt == receipt)
                && !h
                    .pending
                    .as_ref()
                    .and_then(|p| p.undo.as_ref())
                    .is_some_and(|p| p.receipt == receipt)
            {
                continue;
            }
            files.push(self.prepare_undo(&state, link, receipt, resolver, &book)?);
        }
        if files.is_empty() {
            return Err(Stale);
        }
        let files = files
            .into_iter()
            .map(|mut file| {
                if file.view.status == Status::Ready {
                    file.view.status = self.publish_one(scope, None, &file, None, |_| {});
                }
                file.view
            })
            .collect::<Vec<_>>();
        let retry = files
            .iter()
            .any(|f| f.status != Status::Undone)
            .then_some(receipt);
        Ok(Report {
            scope,
            revision: state.revision,
            token: None,
            receipt: retry,
            files,
        })
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
