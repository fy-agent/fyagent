//! A local catalogue is evidence for budgeting, never an execution grant.
//! The approval is single-use and tied to the native row and active project.
use super::*;
use crate::app_config::McpServer;
use crate::services::mcp::{
    capability_list::{self as list, ProbeReport},
    capability_policy as policy,
    catalog_budget::{self as cost, Entry, Limits},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

mod selection;
pub(super) use selection::Selection;

const LIMITS: Limits = Limits {
    project: 8192,
    global: 32768,
    max_age_ms: 24 * 60 * 60 * 1000,
};
const TICKET_LIFETIME: Duration = Duration::from_secs(120);

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Probe {
    server_id: String,
    token: Uuid,
    explicit_consent: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    project: String,
    report: ProbeReport,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    descriptions: Option<selection::Descriptions>,
    previous_verified: Option<(String, String)>,
    drift: bool,
    #[serde(default)]
    superseded: bool,
    #[serde(default)]
    destination_hash: Option<[u8; 32]>,
}
#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Library {
    route: Uuid,
    entries: Vec<Row>,
}

impl Library {
    fn project_rows(&self, project: &str) -> Result<BTreeMap<&str, &Row>> {
        let mut rows = BTreeMap::new();
        for row in self.entries.iter().filter(|r| r.project == project) {
            if rows.insert(row.report.target_id.as_str(), row).is_some() {
                return Err(Storage);
            }
        }
        Ok(rows)
    }
}

struct Ticket {
    issued: Instant,
    scope: Option<Uuid>,
    authority: Option<Uuid>,
    reviewed: policy::Snapshot,
}
#[derive(Default)]
pub(crate) struct Tickets(BTreeMap<Uuid, Ticket>);

// Only disclose the authenticated origin after the strict route parser
// has rejected any path other than /mcp and every form of user information.
fn destination(s: &McpServer) -> Option<&str> {
    if !list::preflight(s, None).supports_catalog {
        return None;
    }
    s.server.get("url")?.as_str()?.strip_suffix("/mcp")
}
fn snapshot(w: &Workspace, server: &McpServer, until: i64) -> policy::Snapshot {
    policy::Snapshot {
        binding: policy::Binding {
            project_id: w.id.to_string(),
            seat_id: w.id.to_string(),
            app_id: "fyagent".into(),
            source_id: server.id.clone(),
            source_digest: list::source_digest(server),
        },
        operation: policy::Operation::Connect,
        facts: None,
        policy_revision: 1,
        generation: 1,
        expires_at: until,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum CatalogState {
    Unverified,
    SourceChanged,
    SchemaChanged,
    Unknown,
    Expired,
    Verified,
}

impl CatalogState {
    /// A replaced source or superseded report is direct evidence of a change.
    /// A historical drift flag alone cannot establish the current schema.
    fn observed(prior: Option<&Row>, digest: &str, cost: Option<u64>, now: i64) -> Self {
        match prior {
            None => Self::Unverified,
            Some(r) if r.report.source_digest != digest => Self::SourceChanged,
            Some(r) if r.superseded => Self::SchemaChanged,
            Some(r) if r.report.unknown_reason.is_some() => Self::Unknown,
            Some(r)
                if r.report.verified_at > 0
                    && now.saturating_sub(r.report.verified_at) >= LIMITS.max_age_ms =>
            {
                Self::Expired
            }
            // A missing cost can also mean clock skew or an unrecognised estimator.
            Some(_) if cost.is_none() => Self::Unknown,
            Some(r) if r.drift => Self::SchemaChanged,
            Some(_) => Self::Verified,
        }
    }

    fn matrix(&self) -> &'static str {
        match self {
            Self::SourceChanged | Self::SchemaChanged => "changed",
            Self::Verified => "current",
            Self::Unverified | Self::Unknown | Self::Expired => "unknown",
        }
    }
}

impl Workspace {
    fn catalogue_key(&self) -> String {
        format!("{}/tool-catalog", self.tenant)
    }
    fn catalog_storage(&self) -> Result<store::Document<Library>> {
        let mut doc = store::read::<Library>(&self.catalogue_key()).map_err(storage)?;
        if doc.value.route != self.route {
            doc.value = Library {
                route: self.route,
                entries: Vec::new(),
            };
        }
        Ok(doc)
    }

    /// A matrix refresh is a local observation, not a request for a probe.
    /// Read a single inventory and never mint or replace a consent ticket.
    pub(crate) fn catalog_drift(&self) -> Result<Value> {
        let scope = self.scope.ok_or(Stale)?;
        let project = self.id.to_string();
        let doc = self.catalog_storage()?;
        let prior = doc.value.project_rows(&project)?;
        let servers = self.db.get_all_mcp_servers().map_err(storage)?;
        let now = chrono::Utc::now().timestamp_millis();
        let mut entries = Vec::with_capacity(servers.len());
        for (id, server) in &servers {
            if server.id != *id {
                return Err(Storage);
            }
            let state = if let Some(&row) = prior.get(id.as_str()) {
                let digest = list::source_digest(server);
                let candidate = Entry {
                    project_id: &project,
                    source_id: id,
                    source_digest: &digest,
                    report: Some(&row.report),
                };
                let single = cost::evaluate(candidate, None, LIMITS, now).single;
                CatalogState::observed(Some(row), &digest, single, now)
            } else {
                CatalogState::Unverified
            };
            entries.push(json!({"serverId":id,"state":state.matrix()}));
        }
        if !self.active() {
            return Err(Stale);
        }
        Ok(json!({"scope":scope,"entries":entries}))
    }

    pub(crate) fn catalog(&self, host: &Host, id: &str) -> Result<Value> {
        if id.is_empty()
            || id.trim() != id
            || id.len() > 512
            || id.chars().any(char::is_control)
            || id.contains('*')
        {
            return Err(UnsafeInput);
        }
        let data = self.catalog_storage()?.value;
        let servers = self.db.get_all_mcp_servers().map_err(storage)?;
        let server = servers.get(id).filter(|s| s.id == id).ok_or(Unavailable)?;
        let project = self.id.to_string();
        let now = chrono::Utc::now().timestamp_millis();
        let info = list::preflight(server, None);
        let known = data.project_rows(&project)?;
        let prior = known.get(id).copied();
        let current = prior.filter(|r| r.report.source_digest == info.source_digest);
        let report = current.filter(|r| !r.superseded).map(|r| &r.report);
        let digests: BTreeMap<_, _> = servers
            .iter()
            .map(|(k, s)| (k.as_str(), list::source_digest(s)))
            .collect();
        // App assignments are global. For the projected project and machine
        // totals include each enabled server once, even if never inspected.
        // Never infer activation from past requests or borrow another project's evidence.
        let active: Vec<_> = servers
            .iter()
            .filter(|(_, s)| !s.apps.enabled_targets().is_empty())
            .map(|(key, _)| Entry {
                project_id: &project,
                source_id: key,
                source_digest: &digests[key.as_str()],
                report: known
                    .get(key.as_str())
                    .filter(|r| !r.superseded)
                    .map(|r| &r.report),
            })
            .collect();
        let budget = cost::evaluate(
            Entry {
                project_id: &project,
                source_id: id,
                source_digest: &info.source_digest,
                report,
            },
            Some(&active),
            LIMITS,
            now,
        );
        let state = CatalogState::observed(prior, &info.source_digest, budget.single, now);
        if !self.active() {
            return Err(Stale);
        }
        let team = self.team_policy()?;
        let token = if info.supports_catalog {
            team.authorize("fyagent", id, destination(server).ok_or(Stale)?, false)?;
            let token = Uuid::new_v4();
            let mut pending = host.catalog_tickets.lock().map_err(|_| Storage)?;
            pending.0.retain(|_, t| {
                t.issued.elapsed() < TICKET_LIFETIME
                    && t.scope == self.scope
                    && t.reviewed.binding.source_id != id
            });
            if pending.0.len() >= 64 {
                return Err(Unavailable);
            }
            pending.0.insert(
                token,
                Ticket {
                    issued: Instant::now(),
                    scope: self.scope,
                    authority: team.stamp,
                    reviewed: snapshot(self, server, now + TICKET_LIFETIME.as_millis() as i64),
                },
            );
            Some(token)
        } else {
            None
        };
        Ok(
            json!({"scope":self.scope,"serverId":id,"token":token,"sourceKind":info.source_kind,
             "supportsCatalog":info.supports_catalog,"destination":destination(server),"state":state,"report":report,"budget":budget}),
        )
    }
    pub(crate) fn probe_catalog(&self, host: &Host, f: Focus, req: Probe) -> Result<Value> {
        if !current(&f) || !req.explicit_consent {
            return Err(UnsafeInput);
        }
        let mut tickets = host.catalog_tickets.try_lock().map_err(|_| Stale)?;
        let ticket = tickets.0.remove(&req.token).ok_or(Stale)?;
        if ticket.scope != self.scope
            || ticket.issued.elapsed() >= TICKET_LIFETIME
            || ticket.reviewed.binding.source_id != req.server_id
        {
            return Err(Stale);
        }
        drop(tickets);
        let mut doc = self.catalog_storage()?;
        // The cached project may have changed since the user reviewed it.
        // Refuse an ambiguous baseline before contacting the service.
        let project = self.id.to_string();
        let old = doc
            .value
            .project_rows(&project)?
            .get(req.server_id.as_str())
            .copied();
        let server = self
            .db
            .get_mcp_server(&req.server_id)
            .map_err(storage)?
            .ok_or(Unavailable)?;
        let team = self.team_policy()?;
        if ticket.authority != team.stamp {
            return Err(Stale);
        }
        let origin = destination(&server).ok_or(Stale)?;
        team.authorize("fyagent", &server.id, origin, false)?;
        let bans = team.catalog_bans(origin);
        let live = snapshot(self, &server, ticket.reviewed.expires_at);
        let now = chrono::Utc::now().timestamp_millis();
        // This connection carries no configuration values, client environment,
        // business data or tool calls. The protocol reader has no execute path.
        let facts = policy::Live {
            current: &live,
            now,
            revoked: false,
            isolated: true,
            bans: Some(&bans),
            active: Some(&[]),
        };
        let confirmation = req.token.to_string();
        let approval = policy::approve(
            Some(policy::Confirmation {
                id: &confirmation,
                reviewed: &ticket.reviewed,
            }),
            None,
            &facts,
        )
        .map_err(|_| Stale)?;
        policy::check(Some(&approval), &facts).map_err(|_| Stale)?;
        let digest = &approval.snapshot().binding.source_digest;
        if !self.active()
            || !current(&f)
            || list::preflight(&server, Some(digest))
                .unknown_reason
                .is_some()
        {
            return Err(Stale);
        }
        let handle = tokio::runtime::Handle::try_current().map_err(|_| Unavailable)?;
        let list::Observation { report, captured } = tokio::task::block_in_place(|| {
            handle.block_on(list::probe_saved(&server, Some(digest)))
        });
        let fresh = self
            .db
            .get_mcp_server(&req.server_id)
            .map_err(storage)?
            .ok_or(Stale)?;
        if self.team_policy()?.stamp != ticket.authority
            || list::source_digest(&fresh) != *digest
            || !current(&f)
            || report.source_digest != *digest
            || !self.active()
        {
            return Err(Stale);
        }
        use sha2::Digest;
        let destination_hash: [u8; 32] =
            sha2::Sha256::digest(destination(&server).ok_or(Stale)?.as_bytes()).into();
        let prior = old.and_then(|r| r.previous_verified.clone());
        let latest = report
            .tool_names_digest
            .clone()
            .zip(report.schema_digest.clone());
        let mut drift = old
            .is_some_and(|r| r.drift || r.report.source_digest != report.source_digest)
            || matches!((&prior,&latest),(Some(a),Some(b)) if a!=b);
        let rows = &mut doc.value.entries;
        // An unauthenticated catalogue has no project input. A different
        // verified schema invalidates older copies, never overwrites evidence
        // for other projects or grants them the new observation.
        if let Some(latest) = &latest {
            for row in rows.iter_mut().filter(|r| {
                r.destination_hash == Some(destination_hash)
                    || (r.report.source_digest == report.source_digest
                        && r.report.target_id == req.server_id)
            }) {
                if row.previous_verified.as_ref().is_some_and(|v| v != latest) {
                    row.superseded = true;
                    row.drift = true;
                    drift = true;
                }
            }
        }
        rows.retain(|r| r.project != project || r.report.target_id != req.server_id);
        rows.push(Row {
            project,
            report,
            descriptions: captured.and_then(selection::Descriptions::from_probe),
            drift,
            previous_verified: latest.or(prior),
            superseded: false,
            destination_hash: Some(destination_hash),
        });
        self.anchor()?;
        let stamp = store::write(&self.catalogue_key(), doc.stamp, &doc.value, || {
            self.active()
        })
        .map_err(storage)?;
        if self.catalog_storage()?.stamp != Some(stamp) {
            return Err(PendingVerification);
        }
        self.catalog(host, &req.server_id)
    }
}
#[cfg(test)]
mod tests;
