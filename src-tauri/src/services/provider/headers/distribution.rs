//! Read-only evidence for the batch planner. A projection never authorizes
//! credential access, edits or a redirect. Only the #502 HeaderPlan can do that.
use super::{
    codex,
    store::{self, Store},
    *,
};
use crate::{
    database::{
        dao::provider_headers::{Ledger, Set},
        Database,
    },
    provider::Provider,
    services::provider::batch_setup::BatchSetupTargetId,
};
use BatchSetupTargetId::Codex;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HeaderSide {
    Source,
    Target,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HeaderKind {
    Literal,
    Env,
    Credential,
    External,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HeaderAction {
    Retain,
    RequiresPlan,
    Unsupported,
    Conflict,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HeaderProjectionRow {
    pub side: HeaderSide,
    pub name: String,
    pub kind: HeaderKind,
    pub sensitive: bool,
    pub action: HeaderAction,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<HeaderCode>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HeaderProjectionSummary {
    pub has_custom_headers: bool,
    pub has_managed_target_headers: bool,
    pub rows: Vec<HeaderProjectionRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocker: Option<HeaderCode>,
}

// Deliberately not serializable. Bind both fingerprints to the native ticket;
// the caller separately binds the actual live file revision and credential version.
pub(crate) struct HeaderProjection {
    pub source_fingerprint: String,
    pub target_fingerprint: String,
    pub summary: HeaderProjectionSummary,
}

impl HeaderProjection {
    pub(crate) fn can_write_direct(&self) -> bool {
        self.summary.blocker.is_none() && self.summary.rows.is_empty()
    }
}

struct Facts {
    side: HeaderSide,
    rows: Vec<HeaderProjectionRow>,
    tags: Vec<String>,
    issue: Option<HeaderCode>,
    managed: bool,
}

impl Facts {
    fn new(side: HeaderSide, app: &str, id: &str) -> Self {
        Self {
            side,
            rows: vec![],
            tags: vec![store::fingerprint(&[
                "distribution-headers-v1",
                match side {
                    HeaderSide::Source => "source",
                    HeaderSide::Target => "target",
                },
                app,
                id,
            ])],
            issue: None,
            managed: false,
        }
    }
    fn stamp(&self) -> String {
        let body = store::fingerprint(&self.tags.iter().map(String::as_str).collect::<Vec<_>>());
        let code = self
            .issue
            .map(|c| HeaderError::from(c).safe_code())
            .unwrap_or_default();
        store::fingerprint(&[&body, &code])
    }
    fn fail(&mut self, code: HeaderCode) {
        self.issue.get_or_insert(code);
    }
    fn record(&mut self, name: &str, kind: HeaderKind, problem: Option<HeaderCode>) {
        if let Some(code) = problem {
            self.fail(code);
        }
        if self.rows.len() >= MAX_ROWS {
            self.fail(HeaderCode::TooManyHeaders);
            return;
        }
        let name = display_name(name);
        self.tags.push(store::fingerprint(&[
            &name,
            match kind {
                HeaderKind::Literal => "literal",
                HeaderKind::Env => "env",
                HeaderKind::Credential => "credential",
                HeaderKind::External => "external",
            },
        ]));
        self.rows.push(HeaderProjectionRow {
            side: self.side,
            name,
            kind,
            sensitive: kind != HeaderKind::Literal || problem.is_some(),
            action: HeaderAction::Conflict,
            code: problem,
        });
    }

    fn external(&mut self, name: &str) {
        if self
            .rows
            .iter()
            .any(|row| row.kind == HeaderKind::External && row.name.eq_ignore_ascii_case(name))
        {
            return;
        }
        self.record(
            name,
            HeaderKind::External,
            Some(HeaderCode::ExternalConflict),
        );
    }
}

fn display_name(raw: &str) -> String {
    let Ok(name) = HeaderName::from_bytes(raw.as_bytes()) else {
        return "x-redacted".into();
    };
    let field = name.as_str();
    if field.len() > 64 || field.starts_with("hc_") || field.starts_with("sk-") {
        return "x-redacted".into();
    }
    field.to_owned()
}

pub(crate) fn inspect(
    db: &Database,
    source: Option<(BatchSetupTargetId, &Provider)>,
    target: BatchSetupTargetId,
    target_provider_id: &str,
    target_base_url: &str,
) -> HeaderProjection {
    inspect_origin(
        db,
        source.map(|(app, p)| (app, p.id.as_str(), Some(p))),
        target,
        target_provider_id,
        target_base_url,
    )
}

pub(crate) fn inspect_origin(
    db: &Database,
    source: Option<(BatchSetupTargetId, &str, Option<&Provider>)>,
    target: BatchSetupTargetId,
    target_provider_id: &str,
    target_base_url: &str,
) -> HeaderProjection {
    let mut from = match source {
        Some((app, id, _)) => Facts::new(HeaderSide::Source, app.as_str(), id),
        None => Facts::new(HeaderSide::Source, "", ""),
    };
    let mut to = Facts::new(HeaderSide::Target, target.as_str(), target_provider_id);
    to.tags.push(store::fingerprint(&[target_base_url]));
    let source_codex = matches!(source, Some((Codex, _, _)));
    let store = if source_codex || target == Codex {
        match Store::observe() {
            Ok(store) => store,
            Err(e) => {
                if source_codex {
                    from.fail(e.code);
                }
                if target == Codex {
                    to.fail(e.code);
                }
                return project(from, to, target, false);
            }
        }
    } else {
        None
    };
    let ledger = store.as_ref().map(|s| &s.ledger);
    let mut same = false;
    if let Some((app, id, provider)) = source {
        if let Err(error) = read_provider(&mut from, db, ledger, app, id, provider) {
            from.fail(error.code);
        }
        if app == Codex && !from.rows.is_empty() {
            let Some(provider) = provider else {
                from.fail(HeaderCode::Stale);
                return project(from, to, target, false);
            };
            if let Ok((_, url)) = store::text(provider).and_then(codex::endpoint) {
                if let Err(error) = require_origin(&url, target_base_url) {
                    from.fail(error.code);
                }
                same =
                    target == Codex && provider.id == target_provider_id && url == target_base_url;
            }
        }
    }
    let mut destination = || -> Result<(), HeaderError> {
        let stored = db
            .get_provider_by_id(target_provider_id, target.as_str())
            .map_err(|_| HeaderCode::Storage)?;
        read_provider(
            &mut to,
            db,
            ledger,
            target,
            target_provider_id,
            stored.as_ref(),
        )?;
        if target == Codex {
            let live = live_codex()?;
            inspect_target(
                &mut to,
                db,
                ledger,
                target_provider_id,
                &live,
                target_base_url,
            )?;
        }
        Ok(())
    };
    if let Err(error) = destination() {
        to.fail(error.code);
    }
    project(from, to, target, same)
}

fn project(
    mut from: Facts,
    mut to: Facts,
    target: BatchSetupTargetId,
    same: bool,
) -> HeaderProjection {
    let retain = same
        && from.managed
        && to.managed
        && from.issue.is_none()
        && to.issue.is_none()
        && !from
            .rows
            .iter()
            .chain(&to.rows)
            .any(|row| row.kind == HeaderKind::Credential);
    let unsupported = target != Codex && !from.rows.is_empty();
    let blocker = from.issue.or(to.issue).or({
        if retain {
            None
        } else if !to.rows.is_empty() && !same {
            Some(HeaderCode::ExternalConflict)
        } else if unsupported {
            Some(HeaderCode::UnsupportedClient)
        } else if !from.rows.is_empty() || !to.rows.is_empty() {
            Some(HeaderCode::PlaintextConfirmationRequired)
        } else {
            None
        }
    });
    let source_fingerprint = from.stamp();
    let target_fingerprint = to.stamp();
    let has_custom_headers = !from.rows.is_empty();
    for row in from.rows.iter_mut().chain(&mut to.rows) {
        row.action = if retain {
            HeaderAction::Retain
        } else if row.code.is_some() {
            HeaderAction::Conflict
        } else if row.side == HeaderSide::Source && unsupported {
            HeaderAction::Unsupported
        } else if blocker == Some(HeaderCode::PlaintextConfirmationRequired) {
            HeaderAction::RequiresPlan
        } else {
            HeaderAction::Conflict
        };
    }
    from.rows.extend(to.rows);
    HeaderProjection {
        source_fingerprint,
        target_fingerprint,
        summary: HeaderProjectionSummary {
            has_custom_headers,
            has_managed_target_headers: to.managed,
            rows: from.rows,
            blocker,
        },
    }
}

fn live_codex() -> Result<Zeroizing<String>, HeaderError> {
    let bytes = crate::config::read_user_file(&crate::codex_config::get_codex_config_path())
        .map_err(|_| HeaderCode::Storage)?
        .unwrap_or_default();
    String::from_utf8(bytes)
        .map(Zeroizing::new)
        .map_err(|_| HeaderCode::ExternalConflict.into())
}

mod observation;
use observation::{inspect_target, read_provider};
#[cfg(test)]
mod tests;
